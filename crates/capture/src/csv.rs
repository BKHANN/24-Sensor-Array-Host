use crate::protocol::append_values;
use chrono::{DateTime, Local};
use std::{
    fmt::Write as _,
    fs::{self, File},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

/// Only the writer thread encodes rows. The timestamp comes from reception.
#[derive(Default)]
pub(crate) struct Batch {
    data: String,
    pub rows: u64,
    columns: usize,
}

impl Batch {
    pub fn push(&mut self, time: DateTime<Local>, values: &[f64]) {
        self.columns = values.len();
        write!(self.data, "{},", time.format("%Y/%m/%d %H:%M:%S")).unwrap();
        append_values(&mut self.data, values);
        self.data.push_str("\r\n");
        self.rows += 1;
    }

    fn header(&self) -> String {
        let mut header = String::from("Time");
        for column in 1..=self.columns {
            write!(header, ",data{column}").unwrap();
        }
        header.push_str("\r\n");
        header
    }
}

pub(crate) struct Csv {
    file: File,
    pub path: PathBuf,
    pub rows: u64,
    bytes: u64,
}

impl Csv {
    pub fn create(directory: &Path, name: &str) -> io::Result<Self> {
        let name = name.trim();
        let name = if name.is_empty() { "data" } else { name };
        if matches!(name, "." | "..")
            || name
                .chars()
                .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "文件名含有非法字符或路径",
            ));
        }
        fs::create_dir_all(directory)?;
        Self::unique(
            directory,
            &format!("{}_{name}", Local::now().format("%Y-%m-%d_%H-%M-%S")),
        )
    }

    fn unique(directory: &Path, stem: &str) -> io::Result<Self> {
        let mut path = directory.join(format!("{stem}.csv"));
        for suffix in 2_u64.. {
            match File::create_new(&path) {
                Ok(file) => {
                    return Ok(Self {
                        file,
                        path,
                        rows: 0,
                        bytes: 0,
                    });
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    path = directory.join(format!("{stem}_{suffix}.csv"));
                }
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(ErrorKind::AlreadyExists, "文件重名"))
    }

    /// Preserve the batch until every byte has been written and synchronised.
    /// On failure this handle is retired. Roll back any partial final line.
    pub fn save(&mut self, batch: &mut Batch) -> io::Result<()> {
        if batch.rows == 0 {
            return Ok(());
        }
        let visible = fs::metadata(&self.path)?;
        if visible.len() != self.bytes {
            return Err(io::Error::other("文件大小被外部修改"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let open = self.file.metadata()?;
            if (visible.dev(), visible.ino()) != (open.dev(), open.ino()) {
                return Err(io::Error::other("原文件已被替换"));
            }
        }
        let header = if self.rows == 0 {
            batch.header()
        } else {
            String::new()
        };
        let result = (|| {
            self.file.write_all(header.as_bytes())?;
            self.file.write_all(batch.data.as_bytes())?;
            self.file.flush()?;
            self.file.sync_data()
        })();
        if let Err(err) = result {
            if let Err(rollback) = self
                .file
                .set_len(self.bytes)
                .and_then(|_| self.file.sync_data())
            {
                return Err(io::Error::other(format!(
                    "{err}，回退失败（{rollback}），原文件末尾可能有残缺或重复记录"
                )));
            }
            return Err(err);
        }
        self.bytes += (header.len() + batch.data.len()) as u64;
        self.rows += batch.rows;
        batch.rows = 0;
        batch.data.clear();
        Ok(())
    }

    /// Save the unconfirmed tail, with its own header and without replacing
    /// the original or following a pre-existing recovery file.
    pub fn recover(&self, batch: &mut Batch) -> io::Result<PathBuf> {
        let directory = self.path.parent().ok_or(ErrorKind::InvalidInput)?;
        let stem = self
            .path
            .file_stem()
            .ok_or(ErrorKind::InvalidInput)?
            .to_string_lossy();
        let mut backup = Self::unique(directory, &format!("{stem}_recovery"))?;
        backup.save(batch)?;
        Ok(backup.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creation_is_exclusive_and_confined_to_directory() {
        let dir = crate::test_directory();
        for name in [
            "../a", r"..\b", "X:foo", "x:y", "..", "/tmp", "a\0b", "a\nb",
        ] {
            assert!(Csv::create(dir.path(), name).is_err(), "{name:?}");
        }
        let default = Csv::create(dir.path(), "  ").unwrap();
        assert_eq!(default.path.parent(), Some(dir.path()));
        assert!(
            default
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with("_data.csv")
        );
        let first = Csv::unique(dir.path(), "实验").unwrap();
        fs::write(&first.path, b"original").unwrap();
        let second = Csv::unique(dir.path(), "实验").unwrap();
        assert_eq!(second.path, dir.path().join("实验_2.csv"));
        assert_eq!(fs::read(&first.path).unwrap(), b"original");
    }

    #[test]
    fn real_write_error_does_not_acknowledge_or_duplicate_previous_rows() {
        let dir = crate::test_directory();
        let mut csv = Csv::create(dir.path(), "test").unwrap();
        let mut batch = Batch::default();
        batch.push(Local::now(), &[1.0]);
        csv.save(&mut batch).unwrap();
        let original = fs::read(&csv.path).unwrap();
        // Re-open the same file read-only. Metadata checks still pass and
        // the OS rejects the actual write, including on privileged test hosts.
        csv.file = File::open(&csv.path).unwrap();
        batch.push(Local::now(), &[2.0]);
        assert!(csv.save(&mut batch).is_err());
        assert_eq!(csv.rows, 1);
        assert_eq!(batch.rows, 1);
        batch.push(Local::now(), &[3.0]);
        let recovery = csv.recover(&mut batch).unwrap();
        let tail = fs::read_to_string(recovery).unwrap();
        assert_eq!(tail.lines().count(), 3);
        assert!(tail.starts_with("Time,data1\r\n"));
        assert!(tail.contains(",2.0\r\n"));
        assert!(tail.ends_with(",3.0\r\n"));
        assert_eq!(original, fs::read(csv.path).unwrap());
    }

    #[test]
    fn flushes_crlf_once_and_recovers_only_unsaved_rows() {
        let dir = crate::test_directory();
        let mut csv = Csv::create(dir.path(), "test").unwrap();
        let time = Local::now();
        let stamp = time.format("%Y/%m/%d %H:%M:%S").to_string();
        let mut batch = Batch::default();
        csv.save(&mut batch).unwrap();
        assert!(fs::read(&csv.path).unwrap().is_empty());
        batch.push(time, &[1.1, 2.0]);
        csv.save(&mut batch).unwrap();
        batch.push(time, &[0.0, 0.0]);
        csv.save(&mut batch).unwrap();
        assert_eq!(csv.rows, 2);
        assert_eq!(
            fs::read_to_string(&csv.path).unwrap(),
            format!("Time,data1,data2\r\n{stamp},1.1,2.0\r\n{stamp},0.0,0.0\r\n")
        );
        batch.push(time, &[3.0, 4.0]);
        // Simulate an external edit. Never append or truncate over it.
        fs::write(&csv.path, b"changed").unwrap();
        assert!(csv.save(&mut batch).is_err());
        assert_eq!(csv.rows, 2);
        assert_eq!(batch.rows, 1);
        let recovery = csv.recover(&mut batch).unwrap();
        assert_eq!(
            fs::read_to_string(&recovery).unwrap(),
            format!("Time,data1,data2\r\n{stamp},3.0,4.0\r\n")
        );
        assert_eq!(fs::read(&csv.path).unwrap(), b"changed");
    }
}
