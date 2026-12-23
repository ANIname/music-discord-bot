//! Дисковый кеш аудио YouTube. Ключ — 11-символьный id видео, поэтому в команду
//! `yt-dlp` и в путь файла не попадает ничего, кроме `[A-Za-z0-9_-]{11}`.
use anyhow::{bail, Context, Result};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{process::Command, sync::Mutex};

/// Проверенный id видео.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VideoId(String);

impl VideoId {
    /// Принимает голый id, `youtu.be/<id>`, `youtube.com/watch?v=<id>`, `/shorts/<id>`.
    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim();
        let candidate = if let Some(i) = s.find("v=") {
            &s[i + 2..]
        } else if let Some(rest) = s.split("youtu.be/").nth(1) {
            rest
        } else if let Some(rest) = s.split("/shorts/").nth(1) {
            rest
        } else {
            s
        };
        let id: String = candidate.chars().take(11).collect();
        let tail_ok = candidate.len() == 11 || candidate.get(11..).is_some_and(|t| t.starts_with(['&', '?', '/', '#']));
        let valid = id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        (valid && tail_ok).then_some(Self(id))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct Cache {
    dir: PathBuf,
    max_bytes: u64,
    ytdlp: String,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Cache {
    pub fn new(dir: PathBuf, max_bytes: u64, ytdlp: String) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir, max_bytes, ytdlp, locks: Mutex::default() })
    }

    pub fn path_of(&self, id: &VideoId) -> PathBuf {
        self.dir.join(format!("{}.opus", id.as_str()))
    }

    /// Уже скачанные id (для радио: оно играет то, что есть на диске).
    pub fn cached_ids(&self) -> Vec<String> {
        std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                (p.extension()? == "opus").then(|| p.file_stem()?.to_str().map(String::from))?
            })
            .filter(|s| VideoId::parse(s).is_some())
            .collect()
    }

    /// Путь к файлу: из кеша или после скачивания. Параллельные запросы одного id ждут один загрузчик.
    pub async fn get(&self, id: &VideoId) -> Result<PathBuf> {
        let path = self.path_of(id);
        if path.exists() {
            touch(&path);
            return Ok(path);
        }
        let lock = self.locks.lock().await.entry(id.as_str().to_owned()).or_default().clone();
        let _g = lock.lock().await;
        if path.exists() {
            touch(&path);
            return Ok(path);
        }
        // Качаем в временное имя и переименовываем: недокачанный файл никогда не станет «кешем».
        let tmp_stem = format!("{}.tmp", id.as_str());
        let out_tmpl = self.dir.join(format!("{tmp_stem}.%(ext)s"));
        let mut cmd = Command::new(&self.ytdlp);
        cmd.args(["--no-playlist", "--no-progress", "--quiet", "-f", "bestaudio", "-x", "--audio-format", "opus", "-o"])
            .arg(&out_tmpl)
            .arg("--") // всё дальше — не флаги
            .arg(format!("https://www.youtube.com/watch?v={}", id.as_str()))
            .kill_on_drop(true);
        let status = tokio::time::timeout(Duration::from_secs(180), cmd.status())
            .await
            .context("yt-dlp: таймаут 180 с")?
            .context("не удалось запустить yt-dlp (установлен и в PATH?)")?;
        let tmp = self.dir.join(format!("{tmp_stem}.opus"));
        if !status.success() || !tmp.exists() {
            let _ = std::fs::remove_file(&tmp);
            bail!("yt-dlp завершился с {status}");
        }
        std::fs::rename(&tmp, &path)?;
        evict(&self.dir, self.max_bytes, &path);
        Ok(path)
    }
}

fn touch(path: &Path) {
    if let Ok(f) = std::fs::File::options().append(true).open(path) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// Удалить самые давние `.opus`, пока размер больше лимита. `keep` не трогаем.
pub fn evict(dir: &Path, max_bytes: u64, keep: &Path) {
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "opus"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, p) in files {
        if total <= max_bytes {
            break;
        }
        if p == keep {
            continue;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn parses_ids_and_urls() {
        for ok in [
            "dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=5",
            "https://youtu.be/dQw4w9WgXcQ?si=abc",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ",
        ] {
            assert_eq!(VideoId::parse(ok).unwrap().as_str(), "dQw4w9WgXcQ", "{ok}");
        }
    }
    #[test]
    fn rejects_injection_and_junk() {
        for bad in ["", "short", "--exec=rm -rf /", "../../etc/passwd", "dQw4w9WgXcQextra", "dQw4w9WgXc;", "v=../../../x"] {
            assert!(VideoId::parse(bad).is_none(), "{bad}");
        }
    }
    #[test]
    fn evicts_oldest_first_and_keeps_new() {
        let d = tempfile::tempdir().unwrap();
        let mk = |name: &str, age: u64| {
            let p = d.path().join(name);
            std::fs::write(&p, vec![0u8; 100]).unwrap();
            let f = std::fs::File::options().append(true).open(&p).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
            p
        };
        let old = mk("aaaaaaaaaaa.opus", 300);
        let mid = mk("bbbbbbbbbbb.opus", 200);
        let new = mk("ccccccccccc.opus", 100);
        evict(d.path(), 150, &new);
        assert!(!old.exists() && !mid.exists() && new.exists());
    }
    /// Подмена yt-dlp: находит значение после `-o`, подставляет расширение и пишет файл.
    #[tokio::test]
    async fn downloads_once_via_fake_ytdlp() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("fake-ytdlp");
        let log = d.path().join("calls.log");
        std::fs::write(&bin, format!("#!/bin/sh\nwhile [ \"$1\" != -o ]; do shift; done\nout=\"$2\"\necho call >> {}\nsleep 0.2\nprintf audio > \"${{out%.%(ext)s}}.opus\"\n", log.display())).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let c = Arc::new(Cache::new(d.path().join("c"), 1 << 20, bin.to_string_lossy().into()).unwrap());
        let id = VideoId::parse("dQw4w9WgXcQ").unwrap();
        let (a, b) = tokio::join!(c.get(&id), c.get(&id));
        assert_eq!(a.unwrap(), b.unwrap());
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1, "два запроса — одна загрузка");
        assert!(c.get(&id).await.unwrap().exists());
        assert!(!d.path().join("c/dQw4w9WgXcQ.tmp.opus").exists());
    }

    #[tokio::test]
    async fn failed_download_leaves_no_cache_entry() {
        let d = tempfile::tempdir().unwrap();
        let c = Cache::new(d.path().to_path_buf(), 1 << 20, "false".into()).unwrap();
        let id = VideoId::parse("dQw4w9WgXcQ").unwrap();
        assert!(c.get(&id).await.is_err());
        assert!(c.cached_ids().is_empty());
    }

    #[test]
    fn cached_ids_lists_only_valid_opus() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("dQw4w9WgXcQ.opus"), b"x").unwrap();
        std::fs::write(d.path().join("dQw4w9WgXcQ.tmp.opus"), b"x").unwrap();
        std::fs::write(d.path().join("notes.txt"), b"x").unwrap();
        let c = Cache::new(d.path().to_path_buf(), 1, "yt-dlp".into()).unwrap();
        assert_eq!(c.cached_ids(), vec!["dQw4w9WgXcQ".to_string()]);
    }
}
