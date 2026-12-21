/* modexp_u64_width.c -- zkvm_zisklib_modexp_u64_c returns the count of the result's
   significant limbs and zeroes the rest of the max(4, ceil(m/4)*4) limbs it may
   write, leaving the words beyond those untouched. The result buffer starts filled
   with 0xaa bytes. Output: byte i = 1 when case i is wrong; byte N = 1 once all ran.
   check_modexp.sh runs it. */
#include <stdint.h>
#include "zkvm_zisklib.h"

#define FILL 0xaaaaaaaaaaaaaaaaULL
static uint64_t res[16];

/* n == want_n, res[0] == r0, res[1..width) == 0 and res[width..16) untouched */
static uint8_t check(uint64_t n, uint64_t want_n, uint64_t r0, int width) {
  int d = n != want_n || res[0] != r0;
  for (int i = 1; i < width; i++) d |= res[i] != 0;
  for (int i = width; i < 16; i++) d |= res[i] != FILL;
  return (uint8_t)d;
}
static void fill(void) { for (int i = 0; i < 16; i++) res[i] = FILL; }

int main(void) {
  volatile uint8_t *O = (volatile uint8_t *)0xC0410000ULL;
  /* 0: 10^2 mod (2^256 + 7), a two-limb modulus with a one-limb result */
  static const uint64_t b0[1] = {10}, e0[1] = {2}, m0[5] = {7, 0, 0, 0, 1};
  fill(); O[0] = check(zkvm_zisklib_modexp_u64_c(b0, 1, e0, 1, m0, 5, res), 4, 100, 8);
  /* 1: an edge case (base 1) with an 8-word modulus */
  static const uint64_t b1[1] = {1}, m1[8] = {7, 0, 0, 0, 1, 0, 0, 0};
  fill(); O[1] = check(zkvm_zisklib_modexp_u64_c(b1, 1, e0, 1, m1, 8, res), 4, 1, 8);
  /* 2: a one-word modulus writes exactly four limbs */
  static const uint64_t m2[1] = {7};
  fill(); O[2] = check(zkvm_zisklib_modexp_u64_c(b0, 1, e0, 1, m2, 1, res), 4, 2, 4);
  /* 3: a 9-word modulus (3 limbs) with a one-limb result zeroes up to 12 words */
  static const uint64_t m3[9] = {7, 0, 0, 0, 0, 0, 0, 0, 1};
  fill(); O[3] = check(zkvm_zisklib_modexp_u64_c(b0, 1, e0, 1, m3, 9, res), 4, 100, 12);
  O[4] = 1;
  return 0;
}
