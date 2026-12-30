//! Where data lives on disk: one private folder per person.

use crate::keys::KeyOverrides;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// The folder that holds everything the app stores.
#[derive(Clone, Debug)]
pub struct Home {
    root: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Person {
    pub id: String,
    /// Tailscale logins allowed to open this person's mail in the web app.
    #[serde(default)]
    pub logins: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub display_name: String,
    pub keys: KeyOverrides,
    pub ai_enabled: bool,
    pub ai_model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            display_name: String::new(),
            keys: KeyOverrides::new(),
            ai_enabled: false,
            ai_model: "qwen3:4b".into(),
        }
    }
}

impl Home {
    /// Uses `MAIL_HOME` when set, otherwise the system's user data folder.
    pub fn open() -> Result<Self> {
        let root = match std::env::var_os("MAIL_HOME") {
            Some(path) => PathBuf::from(path),
            None => dirs::data_dir()
                .context("no user data folder on this system")?
                .join("local-llm-email-manager"),
        };
        Self::at(root)
    }

    pub fn at(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        private_dir(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn client_file(&self) -> PathBuf {
        self.root.join("client.json")
    }

    /// Keeps a private copy of the client file from Google Cloud.
    pub fn save_client(&self, file: &Path) -> Result<()> {
        write_private(&self.client_file(), &fs::read(file)?)
    }

    pub fn people(&self) -> Result<Vec<Person>> {
        Ok(read_json(&self.root.join("people.json"))?.unwrap_or_default())
    }

    pub fn save_people(&self, people: &[Person]) -> Result<()> {
        write_json(&self.root.join("people.json"), &people)
    }

    /// Adds the person if they are new, and returns their folder.
    pub fn add_person(&self, id: &str) -> Result<PersonDir> {
        let dir = self.person(id)?;
        let mut people = self.people()?;
        if !people.iter().any(|p| p.id == id) {
            people.push(Person {
                id: id.into(),
                logins: vec![],
            });
            self.save_people(&people)?;
        }
        Ok(dir)
    }

    /// Lets a Tailscale login open this person's mail. A login maps to one person only.
    pub fn allow_login(&self, id: &str, login: &str) -> Result<()> {
        let login = login.trim().to_lowercase();
        if login.is_empty() {
            bail!("the login is empty");
        }
        let mut people = self.people()?;
        if let Some(other) = people
            .iter()
            .find(|p| p.id != id && p.logins.contains(&login))
        {
            bail!("{login} already opens {}'s mail", other.id);
        }
        let person = people
            .iter_mut()
            .find(|p| p.id == id)
            .with_context(|| format!("there is no person called {id}; sign in first"))?;
        if !person.logins.contains(&login) {
            person.logins.push(login);
        }
        self.save_people(&people)
    }

    /// The person named, or the only one there is.
    pub fn choose(&self, wanted: Option<&str>) -> Result<String> {
        if let Some(id) = wanted {
            return Ok(id.into());
        }
        let people = self.people()?;
        match people.as_slice() {
            [] => Ok("me".into()),
            [one] => Ok(one.id.clone()),
            many => bail!(
                "choose a person with --person: {}",
                many.iter()
                    .map(|p| p.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    pub fn person_for_login(&self, login: &str) -> Result<Option<String>> {
        let login = login.trim().to_lowercase();
        Ok(self
            .people()?
            .into_iter()
            .find(|p| p.logins.contains(&login))
            .map(|p| p.id))
    }

    pub fn person(&self, id: &str) -> Result<PersonDir> {
        let ok = !id.is_empty()
            && id.len() <= 40
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !ok {
            bail!("a person's name may only use letters, digits, - and _");
        }
        let people = self.root.join("people");
        private_dir(&people)?;
        let path = people.join(id);
        private_dir(&path)?;
        Ok(PersonDir { path })
    }
}

/// One person's folder: database, raw mail, Google sign-in and settings.
#[derive(Clone, Debug)]
pub struct PersonDir {
    path: PathBuf,
}

impl PersonDir {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn db_file(&self) -> PathBuf {
        self.path.join("mail.db")
    }
    pub fn token_file(&self) -> PathBuf {
        self.path.join("token.json")
    }
    pub fn signed_in(&self) -> bool {
        self.token_file().exists()
    }
    pub fn settings(&self) -> Result<Settings> {
        Ok(read_json(&self.path.join("settings.json"))?.unwrap_or_default())
    }
    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        write_json(&self.path.join("settings.json"), settings)
    }

    /// Path of a raw email. Gmail ids are plain ASCII; anything else is refused.
    pub fn raw_file(&self, id: &str) -> Result<PathBuf> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            bail!("unexpected message id");
        }
        let shard = &id[id.len().saturating_sub(2)..];
        Ok(self.path.join("raw").join(shard).join(format!("{id}.eml")))
    }

    pub fn write_raw(&self, id: &str, raw: &[u8]) -> Result<()> {
        write_private(&self.raw_file(id)?, raw)
    }

    pub fn read_raw(&self, id: &str) -> Result<Vec<u8>> {
        fs::read(self.raw_file(id)?).context("the original email is not on disk")
    }

    /// Saves an attachment in the user's downloads folder without replacing anything.
    pub fn save_attachment(&self, id: &str, index: usize) -> Result<PathBuf> {
        let file = crate::parse::attachments(&self.read_raw(id)?)
            .into_iter()
            .nth(index)
            .context("no such attachment")?;
        let folder = dirs::download_dir()
            .filter(|d| d.is_dir())
            .or_else(dirs::home_dir)
            .context("no downloads folder")?;
        let name = Path::new(&file.info.name);
        let stem = name.file_stem().unwrap_or_default().to_string_lossy();
        let ext = name
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        for i in 0..1000 {
            let path = folder.join(if i == 0 {
                format!("{stem}{ext}")
            } else {
                format!("{stem} ({i}){ext}")
            });
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut out) => {
                    out.write_all(&file.bytes)?;
                    return Ok(path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        bail!("too many files with this name in the downloads folder")
    }

    /// Takes the named lock if no other process holds it.
    pub fn try_lock(&self, name: &str) -> Result<Option<fs::File>> {
        let file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(self.path.join(format!("{name}.lock")))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => {
            Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
                format!("{} is not valid", path.display())
            })?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    write_private(path, &serde_json::to_vec_pretty(value)?)
}

/// Writes through a temporary file so a crash never leaves half a file behind.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("path has no folder")?;
    private_dir(parent)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let mut options = fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_data().ok();
    fs::rename(&tmp, path)?;
    Ok(())
}

fn private_dir(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(path).with_context(|| format!("cannot create {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Android shared storage has no file modes, so this may fail there.
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).ok();
    }
    Ok(())
}
