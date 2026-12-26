# Native cancellation of deferred disk reads

`NtCancelIoFileEx` uses Flow's deferred FLOWDATA read queue. A non-null request status-block address selects the original request by identity, including reads issued by a sibling thread in the same process. Null selects all pending requests on that handle. The existing completion path publishes `STATUS_CANCELLED` for the canceled read, handles event or callback notification, and stops further file data from reaching its buffer. The separate cancellation status block records success or `STATUS_NOT_FOUND`, with zero information. Win32 last error is unchanged.

This does not add native read submission, overlapped writes, or I/O completion ports. An invalid or overlapping cancellation output is rejected before any pending request is canceled.

Run `tests/pe_cancel_io_qemu.py` for the Win32 regression and set `FLOW_TEST_NT_CANCEL=1` to verify the native path in a separate guest.
