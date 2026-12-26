# Win32 volume length query

`CreateFileA/W` with `\\.\C:`, `GENERIC_READ`, `OPEN_EXISTING` and share-write opens a metadata-only handle to the mounted FLOWDATA partition. `DeviceIoControl` supports `IOCTL_DISK_GET_LENGTH_INFO` on this handle: it returns the size in bytes from the mounted GPT partition, not the whole drive, FAT free space, or a fixed capacity. The synchronous result is eight bytes.

The handle cannot read or write raw sectors, grant write access, lock/dismount a volume, or pass through unrecognized control codes. It does not open physical disks or other volumes. A short, inaccessible or absent result buffer cannot be used to complete a query. `CloseHandle` or process exit releases the handle. These calls do not claim generic IOCTL support.

The source-built offline `tests/pe_volume_query_qemu.py` fixture checks the exact GPT volume size, result length, invalid buffers, unsupported controls, raw-access refusal, and file and stale-handle errors. Set `FLOW_TEST_ALTERNATE_VOLUME=1` to repeat it with a different GPT partition size.

[Microsoft IOCTL_DISK_GET_LENGTH_INFO reference](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_disk_get_length_info)

`NtDeviceIoControlFile` also supports `IOCTL_DISK_GET_LENGTH_INFO` on this same metadata-only handle. The call completes synchronously, writes the eight-byte length, and sets the native status block's `Information` to eight. Short output buffers return `STATUS_BUFFER_TOO_SMALL`; unsupported requests, completion modes, and invalid or overlapping output ranges do not modify either output. Win32 last error is unchanged. No native or Win32 raw access is added.

`tests/pe_nt_device_io_qemu.py` verifies the native result and guards with the normal or alternate partition size.
