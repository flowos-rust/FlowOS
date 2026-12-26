# Bounded BCryptPrimitives ProcessPrng subset

Flow's new pinned `bcryptprimitives.dll` system-module token provides exactly
`BOOL ProcessPrng(PBYTE pbData, SIZE_T cbData)` (Win64). See the
[Microsoft API contract](https://learn.microsoft.com/en-us/windows/win32/seccng/processprng).
It resolves through a normal static import or the original dynamic module and
export lookup, rather than shipping an external DLL or pretending to implement
the full Windows cryptographic subsystem.

A successful, nonempty request is bounded to 4096 bytes. The complete output
range must lie in a writable region belonging to the calling PE process. The
kernel obtains the full result using the existing `account::rdrand_bytes`
routine, which checks CPUID.RDRAND and retries the instruction's carry-status
failure at most ten times per 64-bit word. Only completed output is copied into
the caller's validated buffer, and the used kernel scratch is then wiped.
There is **no** clock, PID, account-salt, or other weak fallback. Flow neither
records nor transmits these bytes. A zero-length request succeeds without
touching the pointer. Success preserves LastError.

Windows documents unconditional success for its own generator; Flow cannot
guarantee that on CPUs without the supported instruction. This subset is
explicitly fail-closed: invalid write ranges return FALSE/ERROR_NOACCESS
(998), requests above 4096 return FALSE/ERROR_INVALID_PARAMETER (87), no
RDRAND returns FALSE/ERROR_NOT_SUPPORTED (50), and exhaustion of the retry
budget returns FALSE/ERROR_GEN_FAILURE (31). All such failures leave the
destination untouched. No Windows cryptographic provider, other BCrypt
export, API-set wildcard, or physical entropy certification is claimed.

Reproduce with a release kernel and offline disposable QEMU guests:

```sh
python3 tests/pe_process_prng_qemu.py \
  --code /path/to/OVMF_CODE_4M.fd --vars /path/to/OVMF_VARS_4M.fd \
  --out /path/to/new-prng-test-evidence
```

Both the guest CPU exposing RDRAND and the one with RDRAND masked must exit
with code 37 after checking CPUID itself, static and dynamic import equality,
pinned module/PEB identity, unknown exports, zero length, read-only, overflow,
cross-range and oversized pointer/size cases, and success/failure output
canaries. The positive guest samples odd lengths and a 4096-byte write;
the negative guest verifies valid nonempty requests fail without modifying
the buffer. Distinct samples and bounds checking establish the tested
behavior, not a cryptographic randomness certification. No random bytes are
printed in the fixture.
