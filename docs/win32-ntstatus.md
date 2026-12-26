# NTSTATUS conversion

`ntdll!RtlNtStatusToDosError` maps the native statuses Flow emits, plus common file, buffer, memory, pipe and timeout statuses, to the corresponding Win32 errors. It preserves customer status codes, recognizes Win32-encoded values, and returns ERROR_MR_MID_NOT_FOUND for codes outside the current table rather than guessing a mapping. This is not the complete Windows message table.

It stores the original status in the calling thread's x64 TEB LastStatusValue, separately from GetLastError. `tests/pe_ntstatus_qemu.py` verifies the static and dynamic binding, a real NT length error, representative direct conversions and fallback, and independent last-status fields in two threads.
