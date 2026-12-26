# Win32 file byte locks

`LockFileEx` and `UnlockFileEx` support synchronous regular files on FLOWDATA. An exclusive lock blocks other handles from reading or writing its range. A shared lock permits reads and blocks writes, including writes from the locking handle. Locks are shared across guest PE processes, but belong to the opening handle; a second handle to the same file is a different owner. The lock follows the resolved FAT directory entry, so alternate spellings of the same entry share its ranges.

Ranges use the 64-bit `OVERLAPPED` offset and can extend past EOF. A conflicting `LOCKFILE_FAIL_IMMEDIATELY` request returns `ERROR_LOCK_VIOLATION`; an ordinary synchronous call yields until the range is available. Unlock requires the exact owned range. Closing the handle or exiting the owning process releases its locks. The table holds 32 ranges. There is no fair wait queue or support for overlapped lock requests.

Win32 streamed reads and writes, pending overlapped reads, and truncate-on-open check the locks. Because Flow's FAT file handles use paths, the Win32 delete and rename paths conservatively refuse locked files, and Win32 copy checks its source for exclusive locks and destination for all locks. This is not general Windows file-sharing enforcement. Native filesystem operations, mapping I/O and non-FLOWDATA files do not participate.

The offline source-built `tests/pe_file_lock_qemu.py` fixture checks two handles, 64-bit offsets, exact unlock, shared/exclusive access, a separate guest process waiting on the same range, and cleanup on close and process exit.

Microsoft references: [LockFileEx](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-lockfileex) and [UnlockFileEx](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-unlockfileex).
