# Native FLOWDATA volume geometry

`NtQueryVolumeInformationFile` accepts `FileFsSizeInformation` and `FileFsFullSizeInformation` on a live FLOWDATA disk file or the metadata-only `C:` volume handle. Total units come from the mounted FAT32 geometry and free units are counted from the FAT, not from the advisory FSInfo sector. With no quotas, caller-available and actual free units are the same. The API reports the logical sector size and sectors per allocation unit, and sets the x64 `IO_STATUS_BLOCK.Information` to the exact structure size on success.

Other information classes and filesystems are not implemented by this path. Short, unwritable and overlapping output ranges, and stale handles, are rejected without touching the outputs. This path never grants raw I/O. It refuses FATs over 262,144 clusters instead of scanning an arbitrarily large FAT with interrupts held or passing off a free-space hint as exact.

`tests/pe_nt_volume_qemu.py` verifies both layouts against a separate host-side read of the actual FAT in the same image, then checks failure paths. `FLOW_TEST_NT_VOLUME_LIMIT=1` runs the oversized-FAT refusal case.
