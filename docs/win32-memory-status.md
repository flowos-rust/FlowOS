# Win32 memory status

`GlobalMemoryStatusEx` accepts the 64-byte x64 `MEMORYSTATUSEX` layout. Set `dwLength` to 64 before calling. An invalid size or inaccessible output fails without writing the structure.

Physical totals use the conventional memory accepted by Flow's frame allocator, not installed DIMM capacity. Availability is the unreserved physical memory after boot, excluding kernel, device and the two reserved PE pools. Physical memory load is derived from those same counters. User allocations inside a reserved pool do not change that physical snapshot.

Flow has no paging file. The fields named `ullTotalPageFile` and `ullAvailPageFile` report the calling process's RAM-backed heap and VirtualAlloc commitment limits and remaining capacity together. The virtual fields report only the caller's VirtualAlloc arena, not the range of x64 addresses. Both free capacities use current allocations rounded to the arena's actual units. Availability describes aggregate capacity, not the largest contiguous allocation or whether a bookkeeping record is available. `ullAvailExtendedVirtual` is zero.

The source-only `tests/pe_memstatus_qemu.py` fixture checks return bounds, load arithmetic, 68 MiB allocations and releases in both 72 MiB arenas, and rejected output arguments inside an offline 1024 MiB QEMU guest.

[Microsoft MEMORYSTATUSEX reference](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/ns-sysinfoapi-memorystatusex)
