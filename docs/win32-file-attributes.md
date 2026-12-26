# Win32 FAT file attributes

`SetFileAttributesA/W` changes real FAT32 metadata for an existing ordinary file on FLOWDATA (`C:`). It accepts HIDDEN, SYSTEM and ARCHIVE, alone or combined. NORMAL by itself clears those bits. `GetFileAttributesA/W` and `FindFirstFileA/W`/`FindNextFileA/W` report FAT32 bits from disk, including the existing directory or read-only bit. Find calls still return hidden and system entries, with their flags, so callers can choose how to display them.

The setter changes only the short directory entry's attribute byte, through the guarded partition writer, and flushes before returning success. It does not change the file contents, timestamp, size, or long name. It refuses root, directory, protected program and system paths, unknown flags, and volumes other than FLOWDATA. It does not set or clear READONLY or implement read-only policy. NTFS metadata reporting is unchanged.

`tests/pe_file_attributes_qemu.py` runs an offline ring-3 fixture that changes and clears the bits of a long-name file through both APIs, checks the getter and listing, reads the unchanged payload, and checks the refusal paths.
