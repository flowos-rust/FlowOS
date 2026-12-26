# Win32 child process creation

`CreateProcessW` can start a separate x64 PE in Flow's other EXE slot. The child has its own mapped image, page tables, PEB, TEB, stacks and file handles. Loading happens on the desktop's kernel stack, not on the caller's syscall stack. The caller yields until launch succeeds or fails. A successful call returns the child's process and primary-thread handles and IDs. The child starts on the same virtual desktop as its parent.

This slice accepts default security, no creation flags or handle inheritance, an ordinary x64 `STARTUPINFOW` with its flags and reserved fields clear, and the caller's existing FLOWDATA current directory. It accepts an explicit application name or a quoted/unquoted first command-line token. Both resolve only to an explicit `.EXE` name on FLOWDATA, without PATH search, shell fallback, extension guessing, UNC or device names. Inputs are ASCII in UTF-16 with the loader's existing path/command limits. No alternate environment/current directory, suspended start, redirected standard handles, job objects, or `STARTUPINFOEX` are implemented. A third simultaneous EXE is refused.

Parent-owned process and primary-thread handles can be waited on and queried with `GetExitCodeProcess` or `GetExitCodeThread` as appropriate. The primary thread can finish before its process. `GetProcessId` accepts the process handle. Closing one handle does not close the other or terminate the child. An exited child's record remains distinct across slot reuse until both handles are closed; Flow's numeric process and thread IDs still identify slots and can be reused. Each parent has eight child handle records. This slice does not give callers generic handles to programs they did not launch.

The offline source-only `tests/pe_create_process_qemu.py` fixture checks a real child in a different address space, command line propagation, primary-thread exit before process exit, refusal while both slots are occupied, distinct handles and retained exit status after slot reuse, and invalid inputs.

[Microsoft CreateProcessW reference](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw)

## Opening a live guest process

`OpenProcess` returns an independent, non-inheritable handle to the current guest or another live PE guest. A handle can request `SYNCHRONIZE`, `PROCESS_QUERY_INFORMATION`, or `PROCESS_QUERY_LIMITED_INFORMATION`. A wait needs synchronize access; `GetProcessId` and `GetExitCodeProcess` need query access. Closing one handle does not invalidate other handles to the same process. An already-open handle retains the original process's exit code after that slot and numeric PID are reused. An inactive slot, an unsupported PID, or the system idle PID cannot be opened.

Flow does not grant rights to modify another program, read or write its memory, terminate it, inherit handles, or target the kernel or native tasks through this API. The process handles share the existing eight-record table with `CreateProcessW`. `tests/pe_open_process_qemu.py` checks access denial, real peer exit/wait, independent handles, closure, and a reused PID across two guest launches.

[Microsoft OpenProcess reference](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-openprocess)
