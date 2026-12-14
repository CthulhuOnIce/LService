//! Minimal streaming ZIP writer (no seeking): every entry uses a data descriptor and ZIP64
//! sizes, so folders of any size can be streamed straight into an HTTP response.
use flate2::{write::DeflateEncoder, Compression};
use std::io::{self, Write};

struct Counting<W: Write> {
    inner: W,
    n: u64,
}

impl<W: Write> Write for Counting<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(b)?;
        self.n += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct Entry {
    name: Vec<u8>,
    method: u16,
    crc: u32,
    comp: u64,
    uncomp: u64,
    offset: u64,
    dos_time: u16,
    dos_date: u16,
    dir: bool,
}

pub struct ZipStream<W: Write> {
    w: Counting<W>,
    entries: Vec<Entry>,
}

fn dos_datetime(t: std::time::SystemTime) -> (u16, u16) {
    let dt: chrono::DateTime<chrono::Local> = t.into();
    use chrono::{Datelike, Timelike};
    let year = (dt.year().clamp(1980, 2107) - 1980) as u16;
    ((dt.hour() as u16) << 11 | (dt.minute() as u16) << 5 | (dt.second() as u16 / 2), year << 9 | (dt.month() as u16) << 5 | dt.day() as u16)
}

/// Writes a file's bytes through an optional deflater while computing CRC and sizes.
pub struct FileWriter<'a, W: Write> {
    zip: &'a mut ZipStream<W>,
    enc: Option<DeflateEncoder<Vec<u8>>>,
    crc: crc32fast::Hasher,
    uncomp: u64,
    comp: u64,
}

impl<W: Write> Write for FileWriter<'_, W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.crc.update(b);
        self.uncomp += b.len() as u64;
        match &mut self.enc {
            Some(e) => {
                e.write_all(b)?;
                let out = std::mem::take(e.get_mut());
                self.comp += out.len() as u64;
                self.zip.w.write_all(&out)?;
            }
            None => {
                self.comp += b.len() as u64;
                self.zip.w.write_all(b)?;
            }
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<W: Write> FileWriter<'_, W> {
    pub fn finish(mut self) -> io::Result<()> {
        if let Some(e) = self.enc.take() {
            let out = e.finish()?;
            self.comp += out.len() as u64;
            self.zip.w.write_all(&out)?;
        }
        let crc = self.crc.clone().finalize();
        let w = &mut self.zip.w;
        w.write_all(&0x08074b50u32.to_le_bytes())?;
        w.write_all(&crc.to_le_bytes())?;
        w.write_all(&self.comp.to_le_bytes())?;
        w.write_all(&self.uncomp.to_le_bytes())?;
        let e = self.zip.entries.last_mut().unwrap();
        e.crc = crc;
        e.comp = self.comp;
        e.uncomp = self.uncomp;
        Ok(())
    }
}

impl<W: Write> ZipStream<W> {
    pub fn new(w: W) -> Self {
        Self { w: Counting { inner: w, n: 0 }, entries: vec![] }
    }

    fn local_header(&mut self, name: &str, method: u16, mtime: std::time::SystemTime, dir: bool) -> io::Result<()> {
        let (t, d) = dos_datetime(mtime);
        let name_b = name.as_bytes().to_vec();
        let offset = self.w.n;
        let w = &mut self.w;
        w.write_all(&0x04034b50u32.to_le_bytes())?;
        w.write_all(&45u16.to_le_bytes())?; // version needed (zip64)
        w.write_all(&(0x0008u16 | 0x0800).to_le_bytes())?; // data descriptor + UTF-8 names
        w.write_all(&method.to_le_bytes())?;
        w.write_all(&t.to_le_bytes())?;
        w.write_all(&d.to_le_bytes())?;
        w.write_all(&0u32.to_le_bytes())?; // crc (in descriptor)
        w.write_all(&u32::MAX.to_le_bytes())?; // sizes in zip64 extra / descriptor
        w.write_all(&u32::MAX.to_le_bytes())?;
        w.write_all(&(name_b.len() as u16).to_le_bytes())?;
        w.write_all(&20u16.to_le_bytes())?; // extra len
        w.write_all(&name_b)?;
        w.write_all(&1u16.to_le_bytes())?;
        w.write_all(&16u16.to_le_bytes())?;
        w.write_all(&0u64.to_le_bytes())?;
        w.write_all(&0u64.to_le_bytes())?;
        self.entries.push(Entry { name: name_b, method, crc: 0, comp: 0, uncomp: 0, offset, dos_time: t, dos_date: d, dir });
        Ok(())
    }

    pub fn add_dir(&mut self, name: &str, mtime: std::time::SystemTime) -> io::Result<()> {
        let n = if name.ends_with('/') { name.to_string() } else { format!("{name}/") };
        self.local_header(&n, 0, mtime, true)?;
        FileWriter { zip: self, enc: None, crc: crc32fast::Hasher::new(), uncomp: 0, comp: 0 }.finish()
    }

    pub fn start_file(&mut self, name: &str, mtime: std::time::SystemTime, deflate: bool) -> io::Result<FileWriter<'_, W>> {
        self.local_header(name, if deflate { 8 } else { 0 }, mtime, false)?;
        Ok(FileWriter { zip: self, enc: deflate.then(|| DeflateEncoder::new(Vec::new(), Compression::fast())), crc: crc32fast::Hasher::new(), uncomp: 0, comp: 0 })
    }

    pub fn finish(mut self) -> io::Result<W> {
        let cd_start = self.w.n;
        let entries = std::mem::take(&mut self.entries);
        for e in &entries {
            let w = &mut self.w;
            w.write_all(&0x02014b50u32.to_le_bytes())?;
            w.write_all(&(45u16 | (3 << 8)).to_le_bytes())?; // made by: unix, so mode bits apply
            w.write_all(&45u16.to_le_bytes())?;
            w.write_all(&(0x0008u16 | 0x0800).to_le_bytes())?;
            w.write_all(&e.method.to_le_bytes())?;
            w.write_all(&e.dos_time.to_le_bytes())?;
            w.write_all(&e.dos_date.to_le_bytes())?;
            w.write_all(&e.crc.to_le_bytes())?;
            w.write_all(&u32::MAX.to_le_bytes())?;
            w.write_all(&u32::MAX.to_le_bytes())?;
            w.write_all(&(e.name.len() as u16).to_le_bytes())?;
            w.write_all(&28u16.to_le_bytes())?; // extra len
            w.write_all(&0u16.to_le_bytes())?; // comment
            w.write_all(&0u16.to_le_bytes())?; // disk
            w.write_all(&0u16.to_le_bytes())?; // internal attrs
            let mode: u32 = if e.dir { 0o040755 } else { 0o100644 };
            w.write_all(&((mode << 16) | if e.dir { 0x10 } else { 0 }).to_le_bytes())?;
            w.write_all(&u32::MAX.to_le_bytes())?; // offset in zip64 extra
            w.write_all(&e.name)?;
            w.write_all(&1u16.to_le_bytes())?;
            w.write_all(&24u16.to_le_bytes())?;
            w.write_all(&e.uncomp.to_le_bytes())?;
            w.write_all(&e.comp.to_le_bytes())?;
            w.write_all(&e.offset.to_le_bytes())?;
        }
        let cd_end = self.w.n;
        let n = entries.len() as u64;
        let w = &mut self.w;
        // zip64 end of central directory record
        w.write_all(&0x06064b50u32.to_le_bytes())?;
        w.write_all(&44u64.to_le_bytes())?;
        w.write_all(&45u16.to_le_bytes())?;
        w.write_all(&45u16.to_le_bytes())?;
        w.write_all(&0u32.to_le_bytes())?;
        w.write_all(&0u32.to_le_bytes())?;
        w.write_all(&n.to_le_bytes())?;
        w.write_all(&n.to_le_bytes())?;
        w.write_all(&(cd_end - cd_start).to_le_bytes())?;
        w.write_all(&cd_start.to_le_bytes())?;
        // locator
        w.write_all(&0x07064b50u32.to_le_bytes())?;
        w.write_all(&0u32.to_le_bytes())?;
        w.write_all(&cd_end.to_le_bytes())?;
        w.write_all(&1u32.to_le_bytes())?;
        // classic end record
        w.write_all(&0x06054b50u32.to_le_bytes())?;
        w.write_all(&0u16.to_le_bytes())?;
        w.write_all(&0u16.to_le_bytes())?;
        w.write_all(&(n.min(0xFFFF) as u16).to_le_bytes())?;
        w.write_all(&(n.min(0xFFFF) as u16).to_le_bytes())?;
        w.write_all(&((cd_end - cd_start).min(u32::MAX as u64) as u32).to_le_bytes())?;
        w.write_all(&u32::MAX.to_le_bytes())?;
        w.write_all(&0u16.to_le_bytes())?;
        w.flush()?;
        Ok(self.w.inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn readable_by_zip_crate() {
        let mut z = ZipStream::new(Vec::new());
        let now = std::time::SystemTime::now();
        z.add_dir("top", now).unwrap();
        let mut f = z.start_file("top/a.txt", now, true).unwrap();
        f.write_all(&b"hello world ".repeat(1000)).unwrap();
        f.finish().unwrap();
        let mut f = z.start_file("top/ünï.bin", now, false).unwrap();
        f.write_all(&[1, 2, 3]).unwrap();
        f.finish().unwrap();
        let bytes = z.finish().unwrap();
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(a.len(), 3);
        let mut s = String::new();
        a.by_name("top/a.txt").unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s.len(), 12000);
        let mut v = vec![];
        a.by_name("top/ünï.bin").unwrap().read_to_end(&mut v).unwrap();
        assert_eq!(v, vec![1, 2, 3]);
        assert!(a.by_name("top/").unwrap().is_dir());
    }

    #[test]
    fn unzip_cli_accepts_it() {
        if std::process::Command::new("unzip").arg("-v").output().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let mut z = ZipStream::new(Vec::new());
        let mut f = z.start_file("x/y.txt", std::time::SystemTime::now(), true).unwrap();
        f.write_all(b"data").unwrap();
        f.finish().unwrap();
        std::fs::write(d.path().join("t.zip"), z.finish().unwrap()).unwrap();
        let o = std::process::Command::new("unzip").args(["-t", "t.zip"]).current_dir(d.path()).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    }
}
