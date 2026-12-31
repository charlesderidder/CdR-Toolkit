use super::*;
use anyhow::ensure;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use std::io::{Seek, SeekFrom, Write};
use tempfile::NamedTempFile;
use zip::{ZipWriter, write::SimpleFileOptions};

const BLOCK: u64 = 1024 * 1024;
type Reply = Response<std::io::Cursor<Vec<u8>>>;
struct Upload {
    file: NamedTempFile,
    target: PathBuf,
    replace: bool,
}
enum Job {
    Send(Upload),
    Receive(fs::File),
}
#[derive(Default)]
pub(super) struct Transfers(Mutex<HashMap<(String, String), (Instant, Arc<Mutex<Job>>)>>);
impl Transfers {
    pub fn clean(&self) {
        self.0
            .lock()
            .unwrap()
            .retain(|_, (when, _)| when.elapsed() < Duration::from_secs(3600));
    }
    pub fn handle(&self, req: &mut Request) -> Result<Reply> {
        let op = request_url(req, "op");
        let key = (
            cookie_token(req).context("sessie")?.to_owned(),
            request_url(req, "id"),
        );
        ensure!(
            !key.1.is_empty() && key.1.len() <= 64,
            "Ongeldige overdracht"
        );
        let path = PathBuf::from(request_url(req, "pad"));
        if op == "cancel" {
            self.0.lock().unwrap().remove(&key);
            return Ok(Response::from_data(vec![]));
        }
        if op == "upload" || op == "download" {
            ensure!(path.is_absolute(), "Kies een map");
            let (job, size) = if op == "upload" {
                let replace = request_url(req, "replace") == "1";
                if path.try_exists()? && !replace {
                    return Ok(json_response(serde_json::json!({"exists":true})));
                }
                let parent = path.parent().context("Doelmap ontbreekt")?;
                fs::create_dir_all(parent)?;
                let file = NamedTempFile::new_in(parent)?;
                (
                    Job::Send(Upload {
                        file,
                        target: path,
                        replace,
                    }),
                    0,
                )
            } else {
                let file = if path.is_dir() {
                    archive(&path)?
                } else {
                    fs::File::open(path)?
                };
                let size = file.metadata()?.len();
                (Job::Receive(file), size)
            };
            let mut jobs = self.0.lock().unwrap();
            ensure!(jobs.len() < 32, "Te veel overdrachten");
            jobs.insert(key, (Instant::now(), Arc::new(Mutex::new(job))));
            return Ok(json_response(serde_json::json!({"size":size})));
        }
        let job = {
            let mut jobs = self.0.lock().unwrap();
            let (time, job) = jobs.get_mut(&key).context("Overdracht verlopen")?;
            *time = Instant::now();
            job.clone()
        };
        let offset = request_url(req, "offset").parse::<u64>()?;
        let mut guard = job.lock().unwrap();
        match (&mut *guard, op.as_str()) {
            (Job::Send(upload), "write") => {
                let mut buf = Vec::new();
                let gzip = request_url(req, "gzip") == "1";
                let reader = req.as_reader().take(BLOCK + 65536);
                if gzip {
                    GzDecoder::new(reader)
                        .take(BLOCK + 1)
                        .read_to_end(&mut buf)?;
                } else {
                    reader.take(BLOCK + 1).read_to_end(&mut buf)?;
                }
                ensure!(
                    buf.len() <= BLOCK as usize
                        && crc32fast::hash(&buf).to_string() == request_url(req, "crc"),
                    "Controle mislukt"
                );
                ensure!(
                    upload.file.as_file().metadata()?.len() == offset,
                    "Ongeldige positie"
                );
                upload.file.write_all(&buf)?;
                Ok(json_response(serde_json::json!({"ok":true})))
            }
            (Job::Send(upload), "finish") => {
                ensure!(
                    upload.file.as_file().metadata()?.len() == offset,
                    "Overdracht onvolledig"
                );
                upload.file.as_file().sync_all()?;
                let tmp = std::mem::replace(&mut upload.file, NamedTempFile::new()?);
                self.0.lock().unwrap().remove(&key);
                if upload.replace {
                    tmp.persist(&upload.target)?;
                } else {
                    tmp.persist_noclobber(&upload.target)?;
                }
                Ok(json_response(serde_json::json!({"ok":true})))
            }
            (Job::Receive(file), "read") => {
                file.seek(SeekFrom::Start(offset))?;
                let mut buf = Vec::new();
                file.take(BLOCK).read_to_end(&mut buf)?;
                let crc = crc32fast::hash(&buf);
                let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
                gzip.write_all(&buf)?;
                let compressed = gzip.finish()?;
                let reply = if compressed.len() < buf.len() {
                    Response::from_data(compressed).with_header(header("Content-Encoding: gzip"))
                } else {
                    Response::from_data(buf)
                };
                Ok(reply.with_header(header(&format!("X-CRC: {crc}"))))
            }
            _ => anyhow::bail!("Onbekende overdrachtsactie"),
        }
    }
}

fn archive(path: &Path) -> Result<fs::File> {
    fn add(zip: &mut ZipWriter<fs::File>, dir: &Path, prefix: &str) -> Result<()> {
        use std::os::windows::fs::MetadataExt;
        for item in fs::read_dir(dir)? {
            let item = item?;
            let path = item.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
            let name = format!("{prefix}{}", item.file_name().to_string_lossy());
            let options = SimpleFileOptions::default().large_file(true);
            if meta.is_dir() {
                zip.add_directory(format!("{name}/"), options)?;
                add(zip, &path, &format!("{name}/"))?;
            } else if meta.is_file() {
                zip.start_file(name, options)?;
                io::copy(&mut fs::File::open(path)?, zip)?;
            }
        }
        Ok(())
    }
    let mut zip = ZipWriter::new(tempfile::tempfile()?);
    add(&mut zip, path, "")?;
    let mut file = zip.finish()?;
    file.rewind()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(jobs: &Transfers, token: &str, query: &str, data: &'static str) -> Result<Reply> {
        let mut req = tiny_http::TestRequest::new()
            .with_method(Method::Post)
            .with_header(header(&format!("Cookie: token={token}")))
            .with_path(&format!("/fs/transfer?id=test&{query}"))
            .with_body(data)
            .into();
        jobs.handle(&mut req)
    }

    #[test]
    fn upload_checks_session_crc_and_length_before_replacing() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("test bestand.txt");
        fs::write(&path, "oud")?;
        let jobs = Transfers::default();
        let start = format!(
            "op=upload&pad={}",
            urlencoding::encode(&path.to_string_lossy())
        );
        let conflict = call(&jobs, "a", &start, "")?;
        assert_eq!(conflict.into_reader().into_inner(), br#"{"exists":true}"#);
        call(&jobs, "a", &format!("{start}&replace=1"), "")?;
        let query = format!("op=write&offset=0&crc={}", crc32fast::hash(b"nieuw"));
        assert!(call(&jobs, "b", &query, "nieuw").is_err());
        assert!(call(&jobs, "a", &query, "fout").is_err());
        call(&jobs, "a", &query, "nieuw")?;
        assert!(call(&jobs, "a", &query, "nieuw").is_err());
        assert!(call(&jobs, "a", "op=finish&offset=4", "").is_err());
        assert_eq!(fs::read_to_string(&path)?, "oud");
        call(&jobs, "a", "op=finish&offset=5", "")?;
        assert_eq!(fs::read_to_string(&path)?, "nieuw");
        Ok(())
    }

    #[test]
    fn cancel_cleans_partial_upload() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("cancel.txt");
        let jobs = Transfers::default();
        call(
            &jobs,
            "a",
            &format!(
                "op=upload&pad={}",
                urlencoding::encode(&path.to_string_lossy())
            ),
            "",
        )?;
        call(&jobs, "a", "op=cancel", "")?;
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
        Ok(())
    }
    #[test]
    fn nested_archive() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("sub"))?;
        fs::write(root.path().join("sub/test.txt"), b"cdr")?;
        let mut zip = zip::ZipArchive::new(archive(root.path())?)?;
        let mut text = String::new();
        zip.by_name("sub/test.txt")?.read_to_string(&mut text)?;
        assert_eq!(text, "cdr");
        Ok(())
    }
}
