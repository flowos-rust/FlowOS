//! Real files through the firmware's Simple File System, with guarded
//! writing.
//!
//! The volume is the EFI/FAT volume Flow OS booted from (found via the
//! Loaded Image protocol, with a fallback to any volume the firmware
//! offers). Reading is open; writing goes through one blunt guard
//! (`Fs::is_writable`): never the top-level EFI folder, never a `.efi`
//! file, never `.`/`..`, never outside this volume. NTFS and other
//! filesystems need drivers of our own -- later work.
//!
//! No allocator: paths, names and listings live in fixed buffers. Names
//! stay UTF-16 (what FAT actually stores) so Arabic file names survive
//! the round trip, with an ASCII view for the terminal.

use core::ffi::c_void;
use core::ptr;

use crate::uefi;

pub const MAX_NAME: usize = 64;
pub const MAX_ENTRIES: usize = 32;

/// A path inside the boot volume. Empty is the root; segments are
/// joined with `\`, the separator UEFI itself expects.
#[derive(Clone, Copy)]
pub struct Path {
    pub wide: [u16; 160],
    pub len: usize,
}

impl Path {
    pub fn root() -> Self {
        Path {
            wide: [0; 160],
            len: 0,
        }
    }

    pub fn is_root(&self) -> bool {
        self.len == 0
    }

    pub fn push(&mut self, name: &[u16]) -> bool {
        let extra = name.len() + usize::from(self.len > 0);
        if self.len + extra >= self.wide.len() {
            return false;
        }
        if self.len > 0 {
            self.wide[self.len] = b'\\' as u16;
            self.len += 1;
        }
        self.wide[self.len..self.len + name.len()].copy_from_slice(name);
        self.len += name.len();
        true
    }

    pub fn pop(&mut self) {
        while self.len > 0 && self.wide[self.len - 1] != b'\\' as u16 {
            self.len -= 1;
        }
        self.len = self.len.saturating_sub(1);
    }

    /// "/Documents/notes" style, for humans. Non-ASCII code units are
    /// kept, so the caller can draw this with the Unicode text path.
    pub fn display(&self, out: &mut [u16; 168]) -> usize {
        out[0] = b'/' as u16;
        let mut n = 1;
        for &ch in &self.wide[..self.len] {
            if n >= out.len() {
                break;
            }
            out[n] = if ch == b'\\' as u16 { b'/' as u16 } else { ch };
            n += 1;
        }
        n
    }

    /// ASCII view of the display path, for the terminal prompt.
    pub fn display_ascii(&self, out: &mut [u8; 96]) -> usize {
        let mut wide = [0u16; 168];
        let n = self.display(&mut wide);
        let mut m = 0;
        for &ch in &wide[..n] {
            if m >= out.len() {
                break;
            }
            out[m] = if (0x20..=0x7e).contains(&ch) {
                ch as u8
            } else {
                b'?'
            };
            m += 1;
        }
        m
    }
}

#[derive(Clone, Copy)]
pub struct Entry {
    pub name: [u16; MAX_NAME],
    pub name_len: usize,
    pub is_dir: bool,
    pub size: u64,
}

impl Entry {
    pub fn empty() -> Self {
        Entry {
            name: [0; MAX_NAME],
            name_len: 0,
            is_dir: false,
            size: 0,
        }
    }

    pub fn name(&self) -> &[u16] {
        &self.name[..self.name_len]
    }

    /// Case-insensitive ASCII match, the way a FAT user expects `cd
    /// documents` to find `Documents`.
    pub fn matches(&self, ascii: &[u8]) -> bool {
        self.name_len == ascii.len()
            && self
                .name()
                .iter()
                .zip(ascii)
                .all(|(&w, &a)| w < 128 && (w as u8).eq_ignore_ascii_case(&a))
    }

    pub fn name_ascii(&self, out: &mut [u8; MAX_NAME]) -> usize {
        for (i, &ch) in self.name().iter().enumerate() {
            out[i] = if (0x20..=0x7e).contains(&ch) {
                ch as u8
            } else {
                b'?'
            };
        }
        self.name_len
    }
}

pub struct Fs {
    root: *mut uefi::FileProtocol,
    /// How many FAT volumes the firmware offered in total.
    pub volumes: usize,
}

impl Fs {
    /// Find the boot volume: Loaded Image names the device we came
    /// from; if that fails, take the first volume that opens.
    pub fn open(boot: &uefi::BootServices, image: uefi::Handle) -> Option<Fs> {
        let mut volumes = [ptr::null_mut::<c_void>(); 8];
        let count = crate::locate_all(boot, &uefi::SIMPLE_FILE_SYSTEM_GUID, &mut volumes);

        let mut preferred: *mut c_void = ptr::null_mut();
        let mut loaded: *mut c_void = ptr::null_mut();
        if unsafe { (boot.handle_protocol)(image, &uefi::LOADED_IMAGE_GUID, &mut loaded) }
            == uefi::SUCCESS
            && !loaded.is_null()
        {
            let device = unsafe { (*(loaded as *mut uefi::LoadedImage)).device_handle };
            if !device.is_null() {
                unsafe {
                    (boot.handle_protocol)(device, &uefi::SIMPLE_FILE_SYSTEM_GUID, &mut preferred)
                };
            }
        }

        let mut candidates = [ptr::null_mut::<c_void>(); 9];
        candidates[0] = preferred;
        candidates[1..1 + count].copy_from_slice(&volumes[..count]);
        for candidate in candidates {
            if candidate.is_null() {
                continue;
            }
            let sfs = candidate as *mut uefi::SimpleFileSystem;
            let mut root: *mut uefi::FileProtocol = ptr::null_mut();
            if unsafe { ((*sfs).open_volume)(sfs, &mut root) } == uefi::SUCCESS && !root.is_null() {
                return Some(Fs {
                    root,
                    volumes: count.max(1),
                });
            }
        }
        None
    }

    /// Open a path read-only. The root itself is returned as-is (and
    /// must not be closed); everything else is a fresh handle.
    fn open_path(&self, path: &Path) -> Option<(*mut uefi::FileProtocol, bool)> {
        if path.is_root() {
            return Some((self.root, false));
        }
        let mut name = [0u16; 161];
        name[..path.len].copy_from_slice(&path.wide[..path.len]);
        let mut handle: *mut uefi::FileProtocol = ptr::null_mut();
        let status = unsafe {
            ((*self.root).open)(
                self.root,
                &mut handle,
                name.as_ptr(),
                uefi::FILE_MODE_READ,
                0,
            )
        };
        if status == uefi::SUCCESS && !handle.is_null() {
            Some((handle, true))
        } else {
            None
        }
    }

    fn close(handle: *mut uefi::FileProtocol, owned: bool) {
        if owned {
            unsafe { ((*handle).close)(handle) };
        }
    }

    /// List a directory, folders first then by name. `.` and `..` are
    /// firmware noise and are skipped.
    pub fn list(&self, path: &Path, out: &mut [Entry; MAX_ENTRIES]) -> Option<usize> {
        let (dir, owned) = self.open_path(path)?;
        unsafe { ((*dir).set_position)(dir, 0) };
        let mut count = 0;
        loop {
            let mut info = uefi::FileInfo {
                size: 0,
                file_size: 0,
                physical_size: 0,
                create_time: uefi::Time::default(),
                last_access_time: uefi::Time::default(),
                modification_time: uefi::Time::default(),
                attribute: 0,
                file_name: [0; 256],
            };
            let mut bytes = core::mem::size_of::<uefi::FileInfo>();
            let status =
                unsafe { ((*dir).read)(dir, &mut bytes, &mut info as *mut _ as *mut c_void) };
            if status != uefi::SUCCESS || bytes == 0 {
                break; // end of directory, or the firmware said no
            }
            let name_len = info
                .file_name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.file_name.len());
            let name = &info.file_name[..name_len];
            if name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16] || name_len == 0 {
                continue;
            }
            if count >= MAX_ENTRIES {
                break;
            }
            let mut entry = Entry::empty();
            entry.name_len = name_len.min(MAX_NAME);
            entry.name[..entry.name_len].copy_from_slice(&name[..entry.name_len]);
            entry.is_dir = info.attribute & uefi::FILE_DIRECTORY != 0;
            entry.size = info.file_size;
            out[count] = entry;
            count += 1;
        }
        Self::close(dir, owned);
        // Insertion sort: folders first, then case-insensitive name.
        for i in 1..count {
            let mut j = i;
            while j > 0 && comes_first(&out[j], &out[j - 1]) {
                out.swap(j, j - 1);
                j -= 1;
            }
        }
        Some(count)
    }

    /// Read up to `out.len()` bytes of a file. Returns bytes read.
    pub fn read(&self, path: &Path, out: &mut [u8]) -> Option<usize> {
        let (file, owned) = self.open_path(path)?;
        if !owned {
            return None; // the root is a directory, not a file
        }
        let mut bytes = out.len();
        let status = unsafe { ((*file).read)(file, &mut bytes, out.as_mut_ptr() as *mut c_void) };
        Self::close(file, owned);
        if status == uefi::SUCCESS {
            Some(bytes.min(out.len()))
        } else {
            None
        }
    }

    /// Resolve a terminal argument against a starting path: segments
    /// split on `/`, with `.`, `..` and a leading `/` for the root.
    /// Each segment must really exist (matched case-insensitively), so
    /// the returned path carries the names as stored on disk. The final
    /// entry is returned too, when there is one.
    pub fn resolve(&self, start: &Path, arg: &[u8]) -> Option<(Path, Option<Entry>)> {
        let mut path = if arg.first() == Some(&b'/') {
            Path::root()
        } else {
            *start
        };
        let mut found = None;
        for segment in arg.split(|&b| b == b'/' || b == b'\\') {
            if segment.is_empty() || segment == b"." {
                continue;
            }
            if segment == b".." {
                path.pop();
                found = None;
                continue;
            }
            let mut entries = [Entry::empty(); MAX_ENTRIES];
            let count = self.list(&path, &mut entries)?;
            let entry = *entries[..count].iter().find(|e| e.matches(segment))?;
            if !path.push(entry.name()) {
                return None;
            }
            found = Some(entry);
        }
        Some((path, found))
    }

    // ---- writing, behind one guard ------------------------------------
    //
    // Every mutation in Flow OS goes through `is_writable` first. The
    // rules are deliberately blunt: nothing at or under the top-level
    // EFI folder (that is where the bootloader lives), no `.efi` file
    // anywhere, no `.`/`..`/empty segments, no characters FAT itself
    // forbids, and never the root. Paths are built from directory
    // listings or validated names, so there is no way to name anything
    // outside this one boot volume in the first place.

    pub fn is_writable(path: &Path) -> bool {
        if path.is_root() {
            return false;
        }
        let mut first = true;
        let mut last: &[u16] = &[];
        for segment in path.wide[..path.len].split(|&c| c == b'\\' as u16) {
            if !valid_name(segment) {
                return false;
            }
            if first && eq_ascii(segment, b"EFI") {
                return false; // the bootloader's home is off limits
            }
            first = false;
            last = segment;
        }
        // No EFI binary anywhere, whatever folder it hides in.
        !(last.len() > 4 && eq_ascii(&last[last.len() - 4..], b".efi"))
    }

    fn open_mode(
        &self,
        path: &Path,
        mode: u64,
        attributes: u64,
    ) -> Option<*mut uefi::FileProtocol> {
        if path.is_root() {
            return None;
        }
        let mut name = [0u16; 161];
        name[..path.len].copy_from_slice(&path.wide[..path.len]);
        let mut handle: *mut uefi::FileProtocol = ptr::null_mut();
        let status =
            unsafe { ((*self.root).open)(self.root, &mut handle, name.as_ptr(), mode, attributes) };
        if status == uefi::SUCCESS && !handle.is_null() {
            Some(handle)
        } else {
            None
        }
    }

    pub fn exists(&self, path: &Path) -> bool {
        match self.open_mode(path, uefi::FILE_MODE_READ, 0) {
            Some(handle) => {
                unsafe { ((*handle).close)(handle) };
                true
            }
            None => false,
        }
    }

    /// Create or replace a file's whole contents, then flush and close
    /// before reporting success -- a save the user can trust after a
    /// reboot, not one still sitting in a firmware cache. A shorter
    /// save truncates through SetInfo, so no old tail survives.
    pub fn write_file(&self, path: &Path, data: &[u8]) -> bool {
        if !Self::is_writable(path) {
            return false;
        }
        let mode = uefi::FILE_MODE_READ | uefi::FILE_MODE_WRITE | uefi::FILE_MODE_CREATE;
        let Some(file) = self.open_mode(path, mode, 0) else {
            return false;
        };
        let mut ok = unsafe { ((*file).set_position)(file, 0) } == uefi::SUCCESS;
        let mut written = 0;
        while ok && written < data.len() {
            let mut chunk = data.len() - written;
            let status = unsafe {
                ((*file).write)(file, &mut chunk, data[written..].as_ptr() as *mut c_void)
            };
            ok = status == uefi::SUCCESS && chunk > 0;
            written += chunk;
        }
        if ok {
            // Truncate to exactly what we wrote. GetInfo first so the
            // name, times and attributes we hand back are the file's own.
            let mut info = uefi::FileInfo {
                size: 0,
                file_size: 0,
                physical_size: 0,
                create_time: uefi::Time::default(),
                last_access_time: uefi::Time::default(),
                modification_time: uefi::Time::default(),
                attribute: 0,
                file_name: [0; 256],
            };
            let mut bytes = core::mem::size_of::<uefi::FileInfo>();
            let got = unsafe {
                ((*file).get_info)(
                    file,
                    &uefi::FILE_INFO_GUID,
                    &mut bytes,
                    &mut info as *mut _ as *mut c_void,
                )
            } == uefi::SUCCESS;
            if got && info.attribute & uefi::FILE_DIRECTORY != 0 {
                ok = false; // a folder is not a file to overwrite
            } else if got && info.file_size != data.len() as u64 {
                info.file_size = data.len() as u64;
                ok = unsafe {
                    ((*file).set_info)(
                        file,
                        &uefi::FILE_INFO_GUID,
                        bytes,
                        &mut info as *mut _ as *mut c_void,
                    )
                } == uefi::SUCCESS;
            }
        }
        if ok {
            ok = unsafe { ((*file).flush)(file) } == uefi::SUCCESS;
        }
        unsafe { ((*file).close)(file) };
        ok
    }

    pub fn create_dir(&self, path: &Path) -> bool {
        if !Self::is_writable(path) || self.exists(path) {
            return false;
        }
        let mode = uefi::FILE_MODE_READ | uefi::FILE_MODE_WRITE | uefi::FILE_MODE_CREATE;
        match self.open_mode(path, mode, uefi::FILE_DIRECTORY) {
            Some(dir) => {
                let ok = unsafe { ((*dir).flush)(dir) } == uefi::SUCCESS;
                unsafe { ((*dir).close)(dir) };
                ok
            }
            None => false,
        }
    }

    /// Delete one file. Folders are refused here on purpose: recursive
    /// deletion has not earned its place yet, and the UI confirms first.
    pub fn delete_file(&self, path: &Path) -> bool {
        if !Self::is_writable(path) {
            return false;
        }
        let mode = uefi::FILE_MODE_READ | uefi::FILE_MODE_WRITE;
        let Some(file) = self.open_mode(path, mode, 0) else {
            return false;
        };
        let mut info = uefi::FileInfo {
            size: 0,
            file_size: 0,
            physical_size: 0,
            create_time: uefi::Time::default(),
            last_access_time: uefi::Time::default(),
            modification_time: uefi::Time::default(),
            attribute: 0,
            file_name: [0; 256],
        };
        let mut bytes = core::mem::size_of::<uefi::FileInfo>();
        let got = unsafe {
            ((*file).get_info)(
                file,
                &uefi::FILE_INFO_GUID,
                &mut bytes,
                &mut info as *mut _ as *mut c_void,
            )
        } == uefi::SUCCESS;
        if got && info.attribute & uefi::FILE_DIRECTORY != 0 {
            unsafe { ((*file).close)(file) };
            return false;
        }
        // Delete closes the handle either way, per the specification.
        (unsafe { ((*file).delete)(file) }) == uefi::SUCCESS
    }
}

fn comes_first(a: &Entry, b: &Entry) -> bool {
    if a.is_dir != b.is_dir {
        return a.is_dir;
    }
    for i in 0..a.name_len.min(b.name_len) {
        let (x, y) = (lower(a.name[i]), lower(b.name[i]));
        if x != y {
            return x < y;
        }
    }
    a.name_len < b.name_len
}

fn lower(ch: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&ch) {
        ch + 32
    } else {
        ch
    }
}

/// One path segment FAT can actually hold: non-empty, not `.` or `..`,
/// none of the characters FAT forbids, no trailing dot or space.
pub fn valid_name(name: &[u16]) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name != [b'.' as u16]
        && name != [b'.' as u16, b'.' as u16]
        && !matches!(name.last(), Some(&c) if c == b'.' as u16 || c == b' ' as u16)
        && name.iter().all(|&c| {
            c >= 0x20
                && !matches!(
                    c as u8,
                    b'\\' | b'/' | b':' | b'*' | b'?' | b'"' | b'<' | b'>' | b'|'
                )
                || c >= 0x80
        })
}

fn eq_ascii(wide: &[u16], ascii: &[u8]) -> bool {
    wide.len() == ascii.len()
        && wide
            .iter()
            .zip(ascii)
            .all(|(&w, &a)| w < 128 && (w as u8).eq_ignore_ascii_case(&a))
}
