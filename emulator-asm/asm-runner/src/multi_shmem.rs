use crate::shmem_sys;
use crate::AsmShmemHeader;
use libc::{close, mmap, munmap, MAP_FAILED, MAP_SHARED, PROT_READ, PROT_WRITE};

use std::{
    io,
    os::raw::c_void,
    ptr,
    sync::atomic::{fence, Ordering},
};
use tracing::debug;

use anyhow::anyhow;
use anyhow::Result;

struct MappedFile {
    fd: i32,
}

/// A shared memory manager that supports multiple contiguous shared memory files.
///
/// This struct reserves a large virtual address range upfront and maps multiple
/// shared memory files (`_0`, `_1`, etc.) into contiguous portions of that range.
///
/// File layout:
/// - `{base_name}_0`: Initial file with size `initial_size`, contains the header
/// - `{base_name}_1`, `_2`, ...: Incremental files with size `incremental_size`
pub(crate) struct AsmMultiShmem<H: AsmShmemHeader> {
    base_name: String,
    reserved_ptr: *mut c_void,
    reserved_size: usize,
    initial_size: usize,
    incremental_size: usize,
    mapped_files: Vec<MappedFile>,
    total_mapped_size: usize,
    unlock_mapped_memory: bool,
    read_write: bool,
    _phantom: std::marker::PhantomData<H>,
}

// SAFETY: the non-auto fields are `reserved_ptr` (a raw pointer into a reserved
// mmap region) and the mapped-file descriptors. The reserved address range is
// fixed for the handle's lifetime and growth only maps into it without moving
// existing mappings, so sending/sharing the handle across threads is sound.
unsafe impl<H: AsmShmemHeader> Send for AsmMultiShmem<H> {}
unsafe impl<H: AsmShmemHeader> Sync for AsmMultiShmem<H> {}

impl<H: AsmShmemHeader> Drop for AsmMultiShmem<H> {
    /// Releases this handle's mappings and descriptors — and deliberately does
    /// *not* `shm_unlink` the segments.
    ///
    /// The segments are named per `(pid, local_rank, hints)`, not per program,
    /// so every program on this worker maps the same ones. Unlinking here would
    /// destroy a segment another program's live handle is still using, and the
    /// name would then be silently re-created by the next setup — leaving the
    /// old inode resident and pinned with nothing able to reach it. Unlinking the
    /// names belongs to the last owner of their `SharedSegments`, and to
    /// `cleanup_stale_shmem()` for a process that died holding one.
    fn drop(&mut self) {
        for file in &self.mapped_files {
            unsafe { close(file.fd) };
        }

        // Unmap the entire reserved region (this handles all the MAP_FIXED mappings too)
        if !self.reserved_ptr.is_null() && self.reserved_size > 0 {
            unsafe {
                if munmap(self.reserved_ptr, self.reserved_size) != 0 {
                    tracing::error!(
                        "munmap failed for multi-shmem '{}': {:?}",
                        self.base_name,
                        io::Error::last_os_error()
                    );
                }
            }
        }
    }
}

impl<H: AsmShmemHeader> AsmMultiShmem<H> {
    /// Opens and maps the initial shared memory file, reserving address space for growth.
    ///
    /// # Arguments
    /// * `base_name` - Base name for shared memory files (files will be `{base_name}_0`, `_1`, etc.)
    /// * `initial_size` - Size of the first file (`_0`)
    /// * `incremental_size` - Size of subsequent files (`_1`, `_2`, ...)
    /// * `max_size` - Total virtual address space to reserve
    /// * `unlock_mapped_memory` - If true, don't use MAP_LOCKED
    /// * `read_write` - If true, open `O_RDWR` and map `PROT_READ|PROT_WRITE`
    ///   (needed only so the region can be registered as default-pinned for GPU
    ///   H2D; the consumer itself never writes).
    pub fn open_and_map(
        base_name: &str,
        initial_size: usize,
        incremental_size: usize,
        max_size: usize,
        unlock_mapped_memory: bool,
        read_write: bool,
    ) -> Result<Self> {
        if base_name.is_empty() {
            return Err(anyhow!("Shared memory base name cannot be empty"));
        }

        if max_size < initial_size {
            return Err(anyhow!(
                "max_size ({}) must be >= initial_size ({})",
                max_size,
                initial_size
            ));
        }

        if incremental_size == 0 {
            return Err(anyhow!("incremental_size must be > 0"));
        }

        // Reserve the entire address range with an anonymous mapping
        // MAP_NORESERVE prevents reserving swap space for the entire range
        let reserved_ptr = unsafe {
            mmap(
                ptr::null_mut(),
                max_size,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
                -1,
                0,
            )
        };

        if reserved_ptr == MAP_FAILED {
            let err = io::Error::last_os_error();
            return Err(anyhow!(
                "Failed to reserve {} bytes of address space for '{}': {}",
                max_size,
                base_name,
                err
            ));
        }

        debug!("Reserved {} bytes at {:p} for multi-shmem '{}'", max_size, reserved_ptr, base_name);

        let mut this = Self {
            base_name: base_name.to_string(),
            reserved_ptr,
            reserved_size: max_size,
            initial_size,
            incremental_size,
            mapped_files: Vec::with_capacity(8),
            total_mapped_size: 0,
            unlock_mapped_memory,
            read_write,
            _phantom: std::marker::PhantomData,
        };

        // Map the initial file (_0)
        if let Err(e) = this.map_file(0) {
            unsafe { munmap(reserved_ptr, max_size) };
            return Err(e);
        }

        this.total_mapped_size = initial_size;

        Ok(this)
    }

    /// Checks if the producer has allocated more space and maps any new files.
    ///
    /// This reads `allocated_size` from the header (always in file `_0`) and maps
    /// any new files that have been created by the producer.
    ///
    /// This does NOT move existing mappings, so pointers and slices to already-mapped data remain valid.
    pub fn check_size_changed(&mut self) -> Result<bool> {
        let allocated_size = self.map_header().allocated_size() as usize;

        if allocated_size <= self.total_mapped_size {
            return Ok(false);
        }

        // The header is the producer's word: a size past the reservation would map files over
        // whatever this process holds after it.
        if allocated_size > self.reserved_size {
            return Err(anyhow!(
                "Multi-shmem '{}': the header claims {} bytes, more than the {} reserved",
                self.base_name,
                allocated_size,
                self.reserved_size
            ));
        }

        // Calculate how many files should exist
        let files_needed = if allocated_size <= self.initial_size {
            1
        } else {
            1 + (allocated_size - self.initial_size).div_ceil(self.incremental_size)
        };

        let current_files = self.mapped_files.len();

        if files_needed <= current_files {
            // Size increased but within current file - just update total
            self.total_mapped_size = allocated_size;
            return Ok(true);
        }

        debug!(
            "Multi-shmem '{}': allocated_size={}, need {} files, have {}",
            self.base_name, allocated_size, files_needed, current_files
        );

        // Map all new files
        for file_idx in current_files..files_needed {
            self.map_file(file_idx)?;
        }

        self.total_mapped_size = allocated_size;

        fence(Ordering::Acquire);

        Ok(true)
    }

    /// Maps a specific file index into the reserved address space.
    fn map_file(&mut self, file_idx: usize) -> Result<()> {
        let file_name = format!("{}_{}", self.base_name, file_idx);

        let open_flags = if self.read_write { libc::O_RDWR } else { libc::O_RDONLY };
        let fd = shmem_sys::open(&file_name, open_flags)?;

        // Calculate the offset where this file should be mapped
        let offset = if file_idx == 0 {
            0
        } else {
            self.initial_size + (file_idx - 1) * self.incremental_size
        };

        let file_size = if file_idx == 0 { self.initial_size } else { self.incremental_size };

        // MAP_FIXED replaces whatever is mapped at the target, so the file must stay inside the
        // reservation.
        if !offset.checked_add(file_size).is_some_and(|end| end <= self.reserved_size) {
            unsafe { close(fd) };
            return Err(anyhow!(
                "Multi-shmem '{}': file {} ({} bytes at offset {}) does not fit in the {} reserved",
                self.base_name,
                file_idx,
                file_size,
                offset,
                self.reserved_size
            ));
        }

        // A file shorter than its slot maps without error, and the first read past its end
        // raises SIGBUS.
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
            let err = io::Error::last_os_error();
            unsafe { close(fd) };
            return Err(anyhow!("fstat failed for '{}': {}", file_name, err));
        }
        // SAFETY: fstat returned 0, so it filled `stat`.
        let file_len = unsafe { stat.assume_init() }.st_size;
        if file_len < file_size as libc::off_t {
            unsafe { close(fd) };
            return Err(anyhow!(
                "Shared memory '{}' holds {} bytes, less than the {} it is mapped as",
                file_name,
                file_len,
                file_size
            ));
        }

        unsafe {
            // For _0, validate that the header has a non-zero allocated size
            if file_idx == 0 {
                let temp_map = mmap(ptr::null_mut(), size_of::<H>(), PROT_READ, MAP_SHARED, fd, 0);
                if temp_map == MAP_FAILED {
                    let err = io::Error::last_os_error();
                    close(fd);
                    return Err(anyhow!("mmap failed for header of '{}': {}", file_name, err));
                }

                let header = (temp_map as *const H).read();
                let allocated_size = header.allocated_size();
                munmap(temp_map, size_of::<H>());

                if allocated_size == 0 {
                    close(fd);
                    return Err(anyhow!("Shared memory '{}' has zero allocated size", file_name));
                }
            }

            let target_addr = self.reserved_ptr.add(offset);

            let mut flags = MAP_SHARED | libc::MAP_FIXED;
            if !self.unlock_mapped_memory {
                flags |= libc::MAP_LOCKED;
            }

            let prot = if self.read_write { PROT_READ | PROT_WRITE } else { PROT_READ };
            let mapped_ptr = mmap(target_addr, file_size, prot, flags, fd, 0);
            if mapped_ptr == MAP_FAILED {
                let err = io::Error::last_os_error();
                close(fd);
                return Err(anyhow!(
                    "mmap(MAP_FIXED) failed for '{}': {} ({} bytes at {:p})",
                    file_name,
                    err,
                    file_size,
                    target_addr
                ));
            }

            debug!(
                "Mapped '{}' ({} bytes) at {:p} (offset {})",
                file_name, file_size, mapped_ptr, offset
            );

            self.mapped_files.push(MappedFile { fd });
        }

        Ok(())
    }

    /// Reads the header from the shared memory (always from file `_0`).
    ///
    /// # Panics
    /// Panics if no files are mapped yet. This is an invariant guard, not an I/O
    /// path: with no mapped files there is no readable header and the read would
    /// be UB. `open_and_map` always maps `_0` and nothing ever unmaps it for the
    /// handle's lifetime, so on a live handle this never fires.
    pub fn map_header(&self) -> H {
        if self.mapped_files.is_empty() {
            panic!("Multi-shmem '{}' has no mapped files, cannot read header", self.base_name);
        }

        unsafe { (self.reserved_ptr as *const H).read() }
    }

    /// Returns the base pointer of the mapped region.
    pub fn mapped_ptr(&self) -> *mut c_void {
        self.reserved_ptr
    }

    /// Returns a pointer to the data area (after the header).
    pub fn data_ptr(&self) -> *mut c_void {
        unsafe { self.reserved_ptr.add(size_of::<H>()) }
    }

    /// Returns the total currently mapped size.
    pub fn total_mapped_size(&self) -> usize {
        self.total_mapped_size
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ShmemWriter;
    use std::ffi::CString;

    #[repr(C)]
    #[derive(Debug)]
    struct TestHeader {
        allocated_size: u64,
        _pad: u64,
    }
    impl AsmShmemHeader for TestHeader {
        fn allocated_size(&self) -> u64 {
            self.allocated_size
        }
    }

    fn create_segment(name: &str, size: usize) {
        let c = CString::new(name).unwrap();
        unsafe {
            libc::shm_unlink(c.as_ptr());
            let fd = libc::shm_open(c.as_ptr(), libc::O_CREAT | libc::O_RDWR, 0o600);
            assert!(fd >= 0);
            assert_eq!(libc::ftruncate(fd, size as libc::off_t), 0);
            libc::close(fd);
        }
    }

    fn unlink_segment(name: &str) {
        let c = CString::new(name).unwrap();
        unsafe { libc::shm_unlink(c.as_ptr()) };
    }

    #[test]
    fn open_and_map_maps_file_zero_and_reads_header() {
        let base = format!("ZISK_unittest_multi_{}", std::process::id());
        let initial = 4096usize;
        let file0 = format!("{base}_0");
        create_segment(&file0, initial);
        // Header's allocated_size at offset 0 must be non-zero.
        {
            let w = ShmemWriter::new(&file0, initial, true).unwrap();
            w.write_u64_at(0, initial as u64).unwrap();
        }

        let m = AsmMultiShmem::<TestHeader>::open_and_map(
            &base,
            initial,
            initial,
            initial * 4,
            true,
            false,
        )
        .unwrap();
        assert_eq!(m.map_header().allocated_size(), initial as u64);
        assert_eq!(m.total_mapped_size(), initial);
        assert!(!m.mapped_ptr().is_null());
        assert!(!m.data_ptr().is_null());
        drop(m); // Frees the reserved range but leaves the segment linked: segments are shared.
        unlink_segment(&file0);
    }

    #[test]
    fn open_and_map_rejects_empty_base_name() {
        assert!(
            AsmMultiShmem::<TestHeader>::open_and_map("", 4096, 4096, 8192, true, false).is_err()
        );
    }

    #[test]
    fn open_and_map_rejects_max_smaller_than_initial() {
        let base = format!("ZISK_unittest_multibad_{}", std::process::id());
        assert!(AsmMultiShmem::<TestHeader>::open_and_map(&base, 8192, 4096, 4096, true, false)
            .is_err());
    }

    const PAGE: usize = 4096;

    /// Writes `allocated` as the header's size in `{base}_0`, `initial` bytes long.
    fn set_allocated(base: &str, initial: usize, allocated: usize) {
        let w = ShmemWriter::new(&format!("{base}_0"), initial, true).unwrap();
        w.write_u64_at(0, allocated as u64).unwrap();
    }

    /// Creates `{base}_N` with the given sizes, `{base}_0` with a header claiming its own size.
    fn create_files(base: &str, sizes: &[usize]) {
        for (idx, size) in sizes.iter().enumerate() {
            create_segment(&format!("{base}_{idx}"), *size);
        }
        set_allocated(base, sizes[0], sizes[0]);
    }

    fn unlink_files(base: &str, count: usize) {
        for idx in 0..count {
            unlink_segment(&format!("{base}_{idx}"));
        }
    }

    #[test]
    fn check_size_changed_maps_growth_inside_the_reservation() {
        let base = format!("ZISK_unittest_multigrow_{}", std::process::id());
        create_files(&base, &[PAGE, PAGE]);

        let mut m =
            AsmMultiShmem::<TestHeader>::open_and_map(&base, PAGE, PAGE, PAGE * 4, true, false)
                .unwrap();
        set_allocated(&base, PAGE, 2 * PAGE);
        let grown = m.check_size_changed();
        let total = m.total_mapped_size();
        drop(m);
        unlink_files(&base, 2);

        assert!(grown.unwrap());
        assert_eq!(total, 2 * PAGE);
    }

    #[test]
    fn check_size_changed_rejects_a_size_past_the_reservation() {
        // Every file the size asks for exists: only the reservation can refuse it.
        let base = format!("ZISK_unittest_multipast_{}", std::process::id());
        create_files(&base, &[PAGE; 5]);

        let mut m =
            AsmMultiShmem::<TestHeader>::open_and_map(&base, PAGE, PAGE, PAGE * 4, true, false)
                .unwrap();
        set_allocated(&base, PAGE, PAGE * 4 + 1);
        let grown = m.check_size_changed();
        let total = m.total_mapped_size();
        drop(m);
        unlink_files(&base, 5);

        assert!(grown.is_err());
        assert_eq!(total, PAGE);
    }

    #[test]
    fn check_size_changed_rejects_a_file_past_the_reservation() {
        // A reservation that is not a whole number of increments: the size fits, the file
        // that holds it would not.
        let base = format!("ZISK_unittest_multitail_{}", std::process::id());
        create_files(&base, &[PAGE, 2 * PAGE]);

        let mut m =
            AsmMultiShmem::<TestHeader>::open_and_map(&base, PAGE, 2 * PAGE, 2 * PAGE, true, false)
                .unwrap();
        set_allocated(&base, PAGE, 2 * PAGE);
        let grown = m.check_size_changed();
        drop(m);
        unlink_files(&base, 2);

        assert!(grown.is_err());
    }

    #[test]
    fn check_size_changed_rejects_a_short_file() {
        let base = format!("ZISK_unittest_multishort_{}", std::process::id());
        create_files(&base, &[PAGE, PAGE / 2]);

        let mut m =
            AsmMultiShmem::<TestHeader>::open_and_map(&base, PAGE, PAGE, PAGE * 4, true, false)
                .unwrap();
        set_allocated(&base, PAGE, 2 * PAGE);
        let grown = m.check_size_changed();
        drop(m);
        unlink_files(&base, 2);

        assert!(grown.is_err());
    }

    #[test]
    fn open_and_map_rejects_a_short_initial_file() {
        let base = format!("ZISK_unittest_multishort0_{}", std::process::id());
        create_files(&base, &[PAGE]);

        let opened =
            AsmMultiShmem::<TestHeader>::open_and_map(&base, 2 * PAGE, PAGE, PAGE * 4, true, false);
        unlink_files(&base, 1);

        assert!(opened.is_err());
    }
}
