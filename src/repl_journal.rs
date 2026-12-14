use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

pub(super) const MAX_SESSION_BYTES: usize = 2 * 1024 * 1024;
pub(super) const MAX_CELL_BYTES: usize = 256 * 1024;
const MAX_ENTRIES: usize = 1024;
const HEADER: &str = "{\"format\":\"ject-repl\",\"version\":1}\n";

pub(super) struct Journal {
    file: File,
    bytes: usize,
    count: usize,
}

impl Journal {
    pub(super) fn create(path: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        file.write_all(HEADER.as_bytes())?;
        file.sync_data()?;
        Ok(Self {
            file,
            bytes: HEADER.len(),
            count: 0,
        })
    }

    pub(super) fn push(&mut self, source: &str) -> io::Result<()> {
        let mut row = serde_json::to_vec(source).map_err(io::Error::other)?;
        row.push(b'\n');
        if source.len() > MAX_CELL_BYTES
            || self.bytes.saturating_add(row.len()) > MAX_SESSION_BYTES
            || self.count >= MAX_ENTRIES
        {
            return Err(invalid("session journal limit reached"));
        }
        self.file.write_all(&row)?;
        self.file.sync_data()?;
        self.bytes += row.len();
        self.count += 1;
        Ok(())
    }

    pub(super) fn count(&self) -> usize {
        self.count
    }
}

pub(super) struct SavedSession {
    pub(super) cells: Vec<String>,
    pub(super) incomplete_tail: bool,
}

impl SavedSession {
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        if !path.metadata()?.is_file() {
            return Err(invalid("session input must be a regular file"));
        }
        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(invalid("session input must be a regular file"));
        }
        let mut data = Vec::new();
        file.take((MAX_SESSION_BYTES + 1) as u64)
            .read_to_end(&mut data)?;
        if data.len() > MAX_SESSION_BYTES {
            return Err(invalid("session journal exceeds 2 MiB"));
        }
        let rest = data
            .strip_prefix(HEADER.as_bytes())
            .ok_or_else(|| invalid("not a supported Ject session journal"))?;
        let mut cells = Vec::new();
        let mut incomplete_tail = false;
        for row in rest.split_inclusive(|byte| *byte == b'\n') {
            if !row.ends_with(b"\n") {
                incomplete_tail = true;
                break;
            }
            if cells.len() >= MAX_ENTRIES {
                return Err(invalid("session journal contains too many cells"));
            }
            let cell: String = serde_json::from_slice(row)
                .map_err(|error| invalid(format!("malformed cell {}: {error}", cells.len() + 1)))?;
            if cell.trim().is_empty() || cell.len() > MAX_CELL_BYTES {
                return Err(invalid(format!(
                    "invalid size for cell {}",
                    cells.len() + 1
                )));
            }
            cells.push(cell);
        }
        Ok(Self {
            cells,
            incomplete_tail,
        })
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
