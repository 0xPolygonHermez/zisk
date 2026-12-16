# Distributed Execution

Generating a ZisK proof means proving the full execution trace of a
program. For real workloads, that trace is too large and too slow to
prove on a single machine. A ZisK cluster splits the trace into
pieces, proves each in parallel on separate machines,
and aggregates the results into a single final proof. Throughput and
latency scale with the number of machines you give it.

This guide covers the three things you need to run distributed
proving: the cluster's architecture, a single-host quickstart that
gets a job through the binaries, and the production path that
deploys the same binaries on bare Linux hosts with systemd.

---

## Architecture

A ZisK cluster is two binaries: a single `zisk-coordinator` and one
or more `zisk-worker` instances.

```
                    ┌─────────────────────────┐
                    │    Host application     │
                    │     (RemoteClient)      │
                    └────────────┬────────────┘
                                 │
                                 │ gRPC :7000
                                 │ prove request
                                 ▼
    ╔════════════════════════════════════════════════════════╗
    ║                    ZisK cluster                        ║
    ║                                                        ║
    ║         ┌──────────────────────────────────┐           ║
    ║         │        zisk-coordinator          │           ║
    ║         │     :7000   :50051   :9090       │           ║
    ║         └───┬──────────┬──────────┬────────┘           ║
    ║             │          │          │                    ║
    ║      assign │   assign │   assign │                    ║
    ║    segments │ segments │ segments │                    ║
    ║             ▼          ▼          ▼                    ║
    ║      ┌──────────┐ ┌──────────┐ ┌──────────┐            ║
    ║      │ worker 1 │ │ worker 2 │ │ worker 3 │            ║
    ║      └─────┬────┘ └─────┬────┘ └─────┬────┘            ║
    ║            │            │            │                 ║
    ║    segment │    segment │    segment │                 ║
    ║      proof │      proof │      proof │                 ║
    ║            ▼            ▼            ▼                 ║
    ║         ┌──────────────────────────────┐               ║
    ║         │      Aggregation tree        │               ║
    ║         └──────────────┬───────────────┘               ║
    ╚════════════════════════│═══════════════════════════════╝
                             │
                             ▼
                    ┌─────────────────┐
                    │   Final proof   │
                    └────────┬────────┘
                             │
                             │ return proof
                             ▼
                    ┌─────────────────────────┐
                    │    Host application     │
                    └─────────────────────────┘
```

### The coordinator

The coordinator is the only stateful process in the cluster. It
exposes a public gRPC interface that hosts use to submit proof
requests, poll job status, and retrieve results. From the host's
point of view, the coordinator is the only endpoint it ever talks
to; workers are an invisible implementation detail.

Internally, the coordinator splits each job into segments, assigns
them to workers, and returns the final proof. It also caches the
proving keys derived from each uploaded guest ELF, so subsequent
jobs for the same program skip the expensive setup step.

### Workers

Workers are the proving processes. Each worker connects outbound to
the coordinator and waits for proof assignments. Workers are
stateless across jobs, holding only the segments they are currently
proving. You can add, remove, or restart them without touching the
coordinator or losing cluster state.

The first worker to send its partial proof to the coordinator is
automatically promoted to aggregator for that job. The aggregator
collects the remaining segment proofs and assembles the final proof,
then returns it to the coordinator.

### Proving pipeline

Once a job is submitted, the coordinator selects workers from the
available pool and runs three phases:

1. **Partial contributions.** Each assigned worker processes its
   segments and returns partial challenges. The coordinator collects
   them and derives a single global challenge.
2. **Prove.** The coordinator broadcasts the global challenge to all
   workers. Each worker computes its partial proofs and returns
   them.
3. **Aggregation.** The first worker to deliver its partial proof is
   promoted to aggregator and builds a binary aggregation tree,
   folding the remaining partial proofs in as they land and
   returning the final proof to the coordinator.

```
Client            Coordinator            Workers
     │                    │                    │
     │  prove(request)    │                    │
     ├───────────────────>│                    │
     │                    │  assign segments   │
     │                    ├───────────────────>│
     │                    │                    │
     │       ╔════════════╧════════════════════╧════════════╗
     │       ║   Phase 1: Partial contributions             ║
     │       ╚════════════╤════════════════════╤════════════╝
     │                    │ partial challenges │
     │                    │<───────────────────┤
     │                    │                    │
     │       ╔════════════╧════════════════════╧════════════╗
     │       ║   Phase 2: Prove                             ║
     │       ╚════════════╤════════════════════╤════════════╝
     │                    │  global challenge  │
     │                    ├───────────────────>│
     │                    │                    │
     │                    │   partial proofs   │
     │                    │<───────────────────┤
     │                    │                    │
     │       ╔════════════╧════════════════════╧════════════╗
     │       ║   Phase 3: Aggregation                       ║
     │       ║   ┌──────────────────────────────┐           ║
     │       ║   │  First worker to reply       │           ║
     │       ║   │  becomes aggregator          │           ║
     │       ║   └──────────────────────────────┘           ║
     │       ╚════════════╤════════════════════╤════════════╝
     │                    │     aggregate      │
     │                    ├───────────────────>│
     │                    │                    │
     │                    │    final proof     │
     │                    │<───────────────────┤
     │   return proof     │                    │
     │<───────────────────┤                    │
     │                    │                    │
     ▼                    ▼                    ▼
```

---

## Quickstart: single-host cluster

This brings up one coordinator and one worker on the same machine,
then submits a real proving job. It is the smallest deployment that
exercises the production binaries end-to-end.

### Prerequisites

- Rust toolchain (`cargo --version` should work)
- ~32 GB free RAM (Assembly emulator preallocates large shared regions)
- Zisk installed. Follow installation guide.

Clone the repo:

```bash
git clone https://github.com/0xPolygonHermez/zisk.git
cd zisk
```
### Start the coordinator

```bash
zisk-coordinator
```

The coordinator binds three default ports on startup:

| Port  | Purpose                                                     |
| ---   | ---                                                         |
| 7000  | Client-facing gRPC API. Host applications connect here.     |
| 50051 | Worker-facing gRPC port. Workers connect here.              |
| 9090  | Prometheus metrics endpoint and `/health` liveness probe.   |

If the coordinator exits with `Address already in use`, override the
offending port:

```bash
zisk-coordinator --api-port 8000 --cluster-port 60000 --metrics-port 5245
```

### Start a worker

In a second terminal:

```bash
zisk-worker --config distributed/deploy/config/worker.toml
```

If you built ZisK with CUDA support and want the worker to use the
GPU, append `--gpu`.

`worker.toml` points the worker at `http://127.0.0.1:50051`, advertises
ten compute units, and sets the log level to info. On a successful
handshake:

```
INFO registered as worker <random-uuid> (capacity 10)
```

The coordinator logs the matching side:

```
INFO worker registered: <random-uid> capacity=10
```

### Health check

With the coordinator and worker both running, verify the cluster in
two steps: a liveness probe and an end-to-end proving job.

**Liveness probe.** In a third terminal:

```bash
curl http://127.0.0.1:9090/health
```

A healthy coordinator returns `200 OK` with an empty body.

**Smoke-test proof.** Submit a real job from the included example:

```bash
cd examples/sha-hasher/host
cargo run --release --bin prove-remote
```

The `prove-remote` binary builds a `ProverClient::remote("http://127.0.0.1:7000")`,
uploads the guest ELF, and waits for the final proof. End-to-end:
the coordinator splits the trace into segments and hands them to the
worker, the worker produces the STARK proofs. Terminals 1 and 2 show the
matching coordinator and worker activity.

### CLI references

A handful of operational knobs are CLI-only and not exposed in the
TOML:

| Flag                            | Default               | Description                              |
| ---                             | ---                   | ---                                      |
| `--proving-key`                 | `~/.zisk/provingKey`  | Path to the proving-key folder           |
| `--elf`                         | (none)                | Path to the ELF file                     |
| `--shared-tables`               | `false`               | Share tables when running in a cluster   |
| `--verify-constraints`          | `false`               | Verify constraints after witness gen     |
| `-n`, `--number-threads-witness`| (none)                | Threads for witness computation          |
| `-g`, `--gpu`                   | `false`               | Enable GPU mode (CUDA build only)        |
| `-t`, `--max-streams`           | (none)                | Maximum GPU streams                      |
| `--memory-margin`               | 2 GiB or 5 %, larger  | Host memory left free while proving: `5%` of the total or a size such as `4G` |

The worker collects the witness inputs within the memory that margin
leaves, in several passes when they do not fit at once. The
`ZISK_COLLECT_BUDGET` environment variable overrides that: a size (`24G`,
`512M`) fixes how much the collected inputs may hold at once, and `off`
collects them in one pass whatever memory is free.

CLI flags override the config file for one-off testing:

```bash
zisk-coordinator --api-port 8000 --cluster-port 60000 --log-level debug
zisk-worker --coordinator-url http://prod-coord:50051 --compute-capacity 32
```

---

## Deployment with scripts

This section deploys the same two binaries on bare hosts under
systemd, the canonical path for a ZisK cluster.

### Prerequisites

- ~32 GB free RAM (for Assembly emulator to preallocate large shared regions)

### Install the coordinator

On the coordinator host run:

```bash
curl https://raw.githubusercontent.com/0xPolygonHermez/zisk/refs/heads/main/distributed/deploy/scripts/coordinator/install.sh | sudo bash
```

The script:

- Creates the zisk system user and group (home /var/empty, no login)
- Drops the zisk-coordinator-server binary at /usr/local/bin/
- Writes the config to /etc/zisk/coordinator.toml (or installs the example if none provided)
- Creates the working directory at /var/lib/zisk with a pre-made .zisk/cache subdir, owned by the service user
- Writes a hardened systemd unit at /etc/systemd/system/zisk-coordinator.service (Linux) or a launchd plist at /Library/LaunchDaemons/ plus a newsyslog rotation rule (macOS)
- Runs systemctl enable --now (or launchctl load) unless --no-start / --no-enable is passed

Verify the service:

* In Linux: 

```bash
sudo systemctl status zisk-coordinator
sudo journalctl -u zisk-coordinator -f
```

* In macOS:

```bash
sudo launchctl print system/com.zisk.coordinator
sudo tail -f /var/log/zisk/zisk-coordinator-server.log
```

If the service is `failed`, the logs above show the underlying
error (most often a port conflict or a missing config field).

#### Configure the coordinator

Every setting is optional; the binary falls back to a built-in
default for anything you leave out.

Override precedence (later wins): built-in defaults → config file →
`ZISK_COORDINATOR_*` environment variables → CLI flags.

Edit `/etc/zisk/coordinator.toml`:

**`[service]`** — coordinator identity.

| Setting       | Default              | Notes                                                            |
| ---           | ---                  | ---                                                              |
| `name`        | `"ZisK Coordinator"` | Shown in logs and status output.                                 |
| `environment` | `development`        | One of `development`, `staging`, `production`. Use `production`. |

**`[server]`** — client-facing gRPC API.

| Setting                     | Default     | Notes                                                                  |
| ---                         | ---         | ---                                                                    |
| `host`                      | `0.0.0.0`   | Listen address. Bind to a specific interface to restrict access.       |
| `port`                      | `7000`      | Client gRPC port. CLI: `--api-port`, env: `ZISK_COORDINATOR_API_PORT`. |
| `shutdown_timeout_seconds`  | `30`        | Drain time after a shutdown signal before forced exit.                 |

**`[coordinator]`** — worker-facing port and core tuning.

| Setting       | Default | Notes                                                                       |
| ---           | ---     | ---                                                                         |
| `port`        | `50051` | Worker gRPC port. CLI: `--cluster-port`, env: `ZISK_COORDINATOR_CLUSTER_PORT`. |
| `config_file` | (none)  | Optional path to a coordinator-core tuning file.                            |

**`[metrics]`** — Prometheus endpoint.

| Setting   | Default   | Notes                                                                     |
| ---       | ---       | ---                                                                       |
| `enabled` | `true`    | Set `false` to disable `/metrics`. `/health` stays available either way.  |
| `host`    | `0.0.0.0` | Listen address for the scrape endpoint.                                   |
| `port`    | `9090`    | Scrape port. CLI: `--metrics-port`, env: `ZISK_COORDINATOR_METRICS_PORT`. |

**`[logging]`** — what gets logged and where.

| Setting     | Default  | Notes                                                                              |
| ---         | ---      | ---                                                                                |
| `level`     | `info`   | `trace`, `debug`, `info`, `warn`, `error`. `RUST_LOG` takes precedence.            |
| `format`    | `pretty` | `pretty`, `json` (production aggregators), or `compact`.                           |
| `file_path` | (none)   | Rotating daily log file. Leave unset on systemd hosts; journald captures stdout.   |

**`[auth]`** — the API keys the client-facing API takes. With neither keys in the config nor
a key file, the API takes every call, and the coordinator warns at startup when it listens
beyond loopback. With either, it refuses every call that does not carry one of the keys as
`authorization: Bearer <key>`, even while there are none; the health service needs no key.

| Setting     | Default | Notes                                                                     |
| ---         | ---     | ---                                                                       |
| `api_keys`  | (none)  | `[[auth.api_keys]]` entries, one per holder: `name` (shown in the logs) and `sha256` (the key's SHA-256 in hex). |
| `keys_file` | (none)  | The file of the keys created through the admin API, written with mode 0600. |

Give each person a key of their own, kept in the config or created through the admin API.
Either way the coordinator keeps only the key's SHA-256. Keys start with `zisk_`; keys made
before that prefix still work.

To keep a key in the config, this prints a new key, to hand to the person, and the entry to
add; restart the coordinator to add or revoke such a key:

```bash
zisk-coordinator api-key generate --name alice
```

```toml
[[auth.api_keys]]
name = "alice"
sha256 = "<64 hex digits>"
```

**`[admin]`** — the operator's admin API, which creates and revokes keys while the
coordinator runs. It listens only on a Unix socket, never on the network.

| Setting        | Default                | Notes                                                    |
| ---            | ---                    | ---                                                      |
| `socket`       | (none)                 | The admin API's Unix socket, created with mode 0660; without it there is no admin API. |
| `allowed_uids` | the coordinator's user | The users, by uid, it takes connections from.            |

```toml
[auth]
keys_file = "/var/lib/zisk-coordinator/api-keys.toml"

[admin]
socket = "/run/zisk-coordinator/admin.sock"
```

Then, as one of those users:

```bash
zisk-coordinator api-key create --name alice   # prints the key: the API takes it at once
zisk-coordinator api-key list                  # holders, where each key is kept, created, last used
zisk-coordinator api-key revoke --name alice   # the API refuses it at once
```

The commands find the socket in the coordinator's config, or take `--socket`. The
coordinator logs every change with the uid that made it, and refuses to start if other
users may change the key file or its directory. Revoking the last key created does not open
the API. Keys in the config are revoked only in the config.

Clients send the key in the `ZISK_COORDINATOR_API_KEY` environment variable, or with
`--api-key` (`RemoteClientBuilder::api_key` in the SDK); prefer the variable, since a flag
shows in the process list. The key travels in clear over plain gRPC: keep the API on a
private network or behind a VPN.

After editing:

* In Linux:

```bash
sudo systemctl restart zisk-coordinator
```

* In macOS:

```bash
sudo launchctl kickstart -k system/com.zisk.coordinator
```

### Install workers

Run the installer, with the following command:

* In Linux:

```bash
curl https://raw.githubusercontent.com/0xPolygonHermez/zisk/refs/heads/main/distributed/deploy/scripts/worker/install.sh | sudo bash
```

* In macOS:

```bash
curl https://raw.githubusercontent.com/0xPolygonHermez/zisk/refs/heads/main/distributed/deploy/scripts/worker/install.sh | sudo bash -s -- --no-mpi
```

This script: 

- Creates the zisk system user and group (home /var/empty, no login)
- Drops the zisk-worker binary at /usr/local/bin/
- Writes the config to /etc/zisk/worker.toml (or installs the example if none provided)
- Creates the working directory at /var/lib/zisk with a pre-made .zisk/cache subdir, owned by the service user
- Writes a hardened systemd unit at /etc/systemd/system/zisk-worker.service (Linux) or a launchd plist at /Library/LaunchDaemons/ plus a newsyslog rotation rule (macOS)
- Runs systemctl enable --now (or launchctl load) unless --no-start / --no-enable is passed

Verify the service:

* In Linux: 

```bash
sudo systemctl status zisk-worker
sudo journalctl -u zisk-worker -f
```

* In macOS:

```bash
sudo launchctl print system/com.zisk.worker
sudo tail -f /var/log/zisk/zisk-worker-server.log
```

The worker starts immediately and uses its default coordinator URL
(`http://127.0.0.1:50051`).

> **Note:** the default URL only works when the worker runs on the
> same host as the coordinator. When deploying workers on separate
> hosts, edit `[coordinator].url` in `/etc/zisk/worker.toml` to point
> at the coordinator's worker-facing port (`50051` by default), then
> restart the service. Confirm registration in the coordinator log:
>
> ```
> INFO worker registered: <random-uuid> capacity=10
> ```

#### Configure the worker

Every setting is optional; the binary falls back to a built-in
default for anything you leave out.

Override precedence (later wins): built-in defaults → config file →
`ZISK_WORKER_*` environment variables → CLI flags.

Edit `/etc/zisk/worker.toml`:

**`[worker]`** — identity, capacity, on-disk location.

| Setting                          | Default                        | Notes                                                                                                                |
| ---                              | ---                            | ---                                                                                                                  |
| `worker_id`                      | random UUID                    | Pin to e.g. the hostname so log correlation works at scale.                                                          |
| `compute_capacity.compute_units` | `10`                           | Start at one unit per physical CPU core (minus two for OS overhead), plus one per GPU stream.                        |
| `environment`                    | `development`                  | `development` or `production`.                                                                                       |
| `inputs_folder`                  | `/var/lib/zisk-worker/inputs`  | Where the worker writes intermediate input files. Override only for a faster disk or separate partition.             |

**`[coordinator]`** — registration target.

| Setting | Default                    | Notes                                              |
| ---     | ---                        | ---                                                |
| `url`   | `http://127.0.0.1:50051`   | gRPC URL of the coordinator's worker-facing port.  |

**`[connection]`** — reaction to network trouble.

| Setting                      | Default | Notes                                                                |
| ---                          | ---     | ---                                                                  |
| `reconnect_interval_seconds` | `5`     | Backoff between reconnect attempts when the coordinator is unreachable or refused the registration (another proving key, the connection limit). |
| `heartbeat_timeout_seconds`  | `30`    | How long to wait for a heartbeat before treating the connection dead.   |

**`[logging]`** — same shape as the coordinator's `[logging]`
table.

**`[telemetry]`** — what the worker tells the coordinator about its host
(see [Monitoring](#monitoring)).

| Setting            | Default | Notes                                                                                 |
| ---                | ---     | ---                                                                                   |
| `enabled`          | `true`  | Report host and process telemetry with the heartbeat. CLI: `--no-telemetry` turns it off. |
| `interval_seconds` | `10`    | Seconds between two samples. The heartbeat, every 5 s, carries the latest.            |

After editing:

* In Linux:

```bash
sudo systemctl restart zisk-worker
```

* In macOS:

```bash
sudo launchctl kickstart -k system/com.zisk.worker
```

### Add more workers

Run the install script on as many hosts as you want. All workers
register against the same coordinator and receive work proportional
to their advertised capacity.

```
   ┌──────────────────────────────┐
   │      Application host        │
   │  ┌────────────────────────┐  │
   │  │     host program       │  │
   │  │     (RemoteClient)     │  │
   │  └───────────┬────────────┘  │
   └──────────────│───────────────┘
                  │
                  │ :7000
                  ▼
   ┌──────────────────────────────┐
   │      Coordinator host        │
   │  ┌────────────────────────┐  │
   │  │    zisk-coordinator    │  │
   │  │  :7000  :50051  :9090  │  │
   │  └───────────▲────────────┘  │
   └──────────────│───────────────┘
                  │
        ┌─────────┼─────────┐
        │ :50051  │ :50051  │ :50051
        │         │         │
   ┌────┴────┐┌───┴─────┐┌──┴──────┐
   │ Worker  ││ Worker  ││ Worker  │
   │ host A  ││ host B  ││ host C  │
   │(32 unit)││(32 unit)││(16 unit)│
   │┌───────┐││┌───────┐││┌───────┐│
   ││zisk-  ││││zisk-  ││││zisk-  ││
   ││worker ││││worker ││││worker ││
   │└───────┘││└───────┘││└───────┘│
   └─────────┘└─────────┘└─────────┘
```

## Monitoring

The coordinator serves everything a dashboard needs on its metrics port
(`9090` by default), at `/metrics`, in the Prometheus text format:

- **Jobs and proofs:** jobs by kind and outcome, each proof's phases,
  steps, costs and input size, the executor's breakdown, the time it took
  each worker, and the last jobs, events and failures.
- **Workers:** each worker's state, registrations, disconnections,
  recoveries, program setups, and the runs that ended themselves (with
  where a panic happened).
- **Worker hosts:** what each worker reports about its host with its
  heartbeat: its processes' memory by MPI rank and assembly service, the
  ZisK shared memory on the host, its cgroup's memory and CPU time, and
  its start-up times.

The coordinator records them as things happen, outside the workers'
proving, and reads the rest from its state when scraped. The full list,
with labels, is at the top of
[`coordinator-server/src/metrics.rs`](https://github.com/0xPolygonHermez/zisk/blob/main/distributed/crates/coordinator-server/src/metrics.rs).

Some series carry one sample per proof, with the time the proof ended,
and each scrape takes the next one: point a single Prometheus at a
coordinator, or two would split them.

### Worker telemetry

A worker reports its host only to the coordinator it registers with, so
the coordinator's `/metrics` covers every worker, including those on hosts
you cannot reach. A thread samples `/proc`, `/sys/fs/cgroup` and
`/dev/shm` every `telemetry.interval_seconds` (Linux only; elsewhere the
worker reports its start-up times alone). The coordinator keeps what it
receives within fixed bounds, shows it only while the worker is
connected, and never acts on it.

To report nothing, start the worker with `--no-telemetry`, or set:

```toml
[telemetry]
enabled = false
```

### Dashboards

[`distributed/deploy/`](https://github.com/0xPolygonHermez/zisk/tree/main/distributed/deploy)
holds a Prometheus configuration, its recording rules, and six Grafana
dashboards:

| Dashboard               | Shows                                                                                              |
| ---                     | ---                                                                                                |
| **Live**                | The cluster now: each worker's state, the running job, proof-time statistics, the last jobs, failures and events, the coordinator's host. |
| **Executions & proofs** | Totals, throughput, each proof's phases, the executor's breakdown, costs, proof time against input size and steps, each worker's phases, program setups. |
| **Recovery**            | Cancellations, recoveries and how long they took, worker start-up times, exits and panics.          |
| **Resources**           | Each worker's memory by process and by type, the ZisK shared memory, CPU, the host's memory.       |
| **GPUs**                | Each GPU's use, memory, power, temperature, clocks and throttling.                                 |
| **Host**                | One host: CPU (per CPU and per socket), memory and NUMA, pressure, disks, network, hardware health. |

The host and GPU panels read
[node_exporter](https://github.com/prometheus/node_exporter) and
[nvidia_gpu_exporter](https://github.com/utkuozdemir/nvidia_gpu_exporter),
which run on each host next to the worker. Give every scrape target a
`cluster` label and a `host` label: the dashboards' selectors filter on
them. The Host dashboard's per-socket and NUMA panels need node_exporter's
`--collector.cpu.info` and `--collector.meminfo_numa`, and its failed-units
panels `--collector.systemd`.

The docker-compose stack starts all of it:

```bash
docker compose -f distributed/deploy/docker/compose.yaml up --scale worker=4
# with the GPU exporter (needs the NVIDIA container toolkit)
docker compose -f distributed/deploy/docker/compose.yaml --profile gpu up --scale worker=4
```

Grafana is then at `http://localhost:3000` and Prometheus at
`http://localhost:9090`.

The dashboards are generated by
`distributed/deploy/grafana/generator/zisk_dashboards.py`, together with
the recording rules. To change a dashboard, change the script and run it
again:

```bash
python3 distributed/deploy/grafana/generator/zisk_dashboards.py
```
