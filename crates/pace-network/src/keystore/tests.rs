//! The decisions about where a key is kept, on a machine made of stores
//! that live in memory: which store a key for each use goes to, that
//! moving a key keeps its public half, that a store's failure never
//! makes a new identity, and that a key with no store stays a private
//! file and says why.

use super::*;
use std::{
    collections::HashMap,
    sync::{Mutex, atomic::AtomicBool, atomic::Ordering},
};

/// What a pretend machine's stores hold, shared by its holder and sealer.
#[derive(Default)]
struct Chip {
    held: Mutex<HashMap<String, Vec<u8>>>,
    sealed: Mutex<HashMap<String, Vec<u8>>>,
    /// The chip refuses new keys, with this reason.
    broken: AtomicBool,
    /// The person is at the machine, for a store that asks by itself.
    person: AtomicBool,
    /// This program cannot put the system's question on a screen (a Mac
    /// reached over SSH).
    no_screen: AtomicBool,
    /// What a store that asks by itself told the person each time it
    /// asked: the change the key was wanted for.
    told: Mutex<Vec<String>>,
}

struct FakeHolder(Arc<Chip>);
struct FakeSealer(Arc<Chip>);

impl Holder for FakeHolder {
    fn store(&self) -> Store {
        Store::Tpm
    }

    fn create(&self, _label: &str) -> Result<Made, String> {
        if self.0.broken.load(Ordering::SeqCst) {
            return Err("the pretend chip is not there".to_owned());
        }
        let id = random_name();
        self.0
            .held
            .lock()
            .unwrap()
            .insert(id.clone(), generate_pkcs8());
        let handle = Handle::from([("id".to_owned(), id)]);
        let (point, signer) = self.open(&handle)?;
        Ok((handle, point, signer))
    }

    fn open(&self, handle: &Handle) -> Result<([u8; 65], Arc<dyn Signer>), String> {
        let held = self.0.held.lock().unwrap();
        let der = held
            .get(&handle["id"])
            .ok_or_else(|| "this chip didn't make it".to_owned())?;
        let key = Software::from_pkcs8(der)?;
        Ok((key.point(), Arc::new(key)))
    }

    fn forget(&self, handle: &Handle) {
        self.0.held.lock().unwrap().remove(&handle["id"]);
    }
}

impl Sealer for FakeSealer {
    fn store(&self) -> Store {
        Store::TpmSealed
    }

    fn seal(&self, secret: &[u8], _label: &str) -> Result<Handle, String> {
        if self.0.broken.load(Ordering::SeqCst) {
            return Err("the pretend chip is not there".to_owned());
        }
        let id = random_name();
        self.0
            .sealed
            .lock()
            .unwrap()
            .insert(id.clone(), secret.to_vec());
        Ok(Handle::from([("id".to_owned(), id)]))
    }

    fn unseal(&self, handle: &Handle, _to: &str) -> Result<Vec<u8>, String> {
        self.0
            .sealed
            .lock()
            .unwrap()
            .get(&handle["id"])
            .cloned()
            .ok_or_else(|| "this chip didn't seal it".to_owned())
    }

    fn forget(&self, handle: &Handle) {
        self.0.sealed.lock().unwrap().remove(&handle["id"]);
    }
}

/// A store that asks for its person by itself: it seals for anyone and
/// opens only while the person is there, telling them what for. As the
/// store `.1`: a Mac's Keychain item, which is tied to the program that
/// kept it, or a Secure Enclave key found by a blob, which is not.
struct FakeAsking(Arc<Chip>, Store);

impl Sealer for FakeAsking {
    fn store(&self) -> Store {
        self.1
    }

    fn seal(&self, secret: &[u8], label: &str) -> Result<Handle, String> {
        FakeSealer(self.0.clone()).seal(secret, label)
    }

    fn unseal(&self, handle: &Handle, to: &str) -> Result<Vec<u8>, String> {
        if !self.0.person.load(Ordering::SeqCst) {
            return Err("nobody answered the system's question".to_owned());
        }
        self.0.told.lock().unwrap().push(to.to_owned());
        FakeSealer(self.0.clone()).unseal(handle, to)
    }

    fn forget(&self, handle: &Handle) {
        FakeSealer(self.0.clone()).forget(handle);
    }

    fn ready(&self) -> Result<(), String> {
        if self.0.no_screen.load(Ordering::SeqCst) {
            return Err("this program wasn't started at the screen".to_owned());
        }
        Ok(())
    }
}

/// A machine: its chip if it has one, who can be asked in the program
/// running on it, and whether its system can ask for the person itself,
/// for this program alone (`system_asks`).
struct Machine {
    chip: Option<Arc<Chip>>,
    asking: Asking,
    system_asks: bool,
}

impl Machine {
    fn with_chip() -> (Self, Arc<Chip>) {
        let chip = Arc::new(Chip::default());
        (Self::on(&chip, Asking::Off), chip)
    }

    /// Another program on the machine with this chip.
    fn on(chip: &Arc<Chip>, asking: Asking) -> Self {
        Self {
            chip: Some(chip.clone()),
            asking,
            system_asks: false,
        }
    }

    fn bare() -> Self {
        Self {
            chip: None,
            asking: Asking::Off,
            system_asks: false,
        }
    }
}

impl Stores for Machine {
    fn holders(&self, use_: KeyUse) -> Vec<Box<dyn Holder>> {
        match &self.chip {
            Some(chip) if !use_.movable() => vec![Box::new(FakeHolder(chip.clone()))],
            _ => Vec::new(),
        }
    }

    fn sealers(&self, use_: KeyUse, _path: &Path) -> Vec<Box<dyn Sealer>> {
        let Some(chip) = &self.chip else {
            return Vec::new();
        };
        let mut sealers: Vec<Box<dyn Sealer>> = Vec::new();
        if self.system_asks && use_ == KeyUse::Root {
            sealers.push(Box::new(FakeAsking(chip.clone(), Store::KeychainPresence)));
        }
        sealers.push(Box::new(FakeSealer(chip.clone())));
        sealers
    }

    fn holder(&self, store: Store) -> Option<Box<dyn Holder>> {
        let chip = self.chip.as_ref()?;
        (store == Store::Tpm).then(|| Box::new(FakeHolder(chip.clone())) as Box<dyn Holder>)
    }

    fn sealer(&self, store: Store) -> Option<Box<dyn Sealer>> {
        let chip = self.chip.as_ref()?;
        match store {
            Store::TpmSealed => Some(Box::new(FakeSealer(chip.clone()))),
            Store::KeychainPresence => Some(Box::new(FakeAsking(chip.clone(), store))),
            _ => None,
        }
    }

    fn asking(&self) -> Asking {
        self.asking.clone()
    }
}

/// A person who types these answers, in order, and then walks away.
struct Person {
    answers: Mutex<std::collections::VecDeque<Option<&'static str>>>,
    asked: Mutex<Vec<Ask>>,
}

impl Person {
    fn typing(answers: &[Option<&'static str>]) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.iter().copied().collect()),
            asked: Mutex::default(),
        })
    }

    fn asked(&self) -> Vec<Ask> {
        self.asked.lock().unwrap().clone()
    }
}

impl Asker for Person {
    fn ask(&self, ask: Ask) -> Option<String> {
        self.asked.lock().unwrap().push(ask);
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .flatten()
            .map(str::to_owned)
    }
}

/// The question that opens a key, as a test that names no change sees
/// it.
fn open(wrong: bool) -> Ask {
    Ask::Open {
        wrong,
        to: USE.to_owned(),
        impact: KeyImpact::Routine,
    }
}

/// The question that chooses a passphrase, the first time it is put.
fn choose(offered: bool) -> Ask {
    Ask::Choose {
        offered,
        weak: None,
    }
}

fn key_in(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("device-key.pem")
}

/// A device's key is made in the chip and never leaves it: nothing in the
/// folder holds the key, and the program holding it cannot read it.
#[test]
fn a_devices_key_is_made_in_hardware_and_stays_there() {
    let dir = tempfile::tempdir().unwrap();
    let (machine, chip) = Machine::with_chip();
    let use_ = KeyUse::Device;
    let pem = dir.path().join(format!("{use_:?}.pem"));
    let made = load_or_create_in(&machine, &pem, use_).unwrap();
    assert_eq!(made.kept.store, Store::Tpm);
    assert!(made.pkcs8.is_none(), "a held key is not readable");
    assert!(!pem.exists(), "no key file is written");
    let der = chip.held.lock().unwrap().values().last().cloned().unwrap();
    let note = fs::read_to_string(note_path(&pem)).unwrap();
    assert!(!note.contains(&B64.encode(&der)), "the note holds no key");
    let again = load_or_create_in(&machine, &pem, use_).unwrap();
    assert_eq!(again.point, made.point, "the same key next time");
    assert_eq!(chip.held.lock().unwrap().len(), 1);
    assert!(chip.sealed.lock().unwrap().is_empty());
}

/// A host's key and the root key are sealed, never held: their holder
/// must be able to hand them on (to the system service, to another admin
/// device).
#[test]
fn a_key_that_must_move_is_sealed_and_can_be_read_by_its_holder() {
    let dir = tempfile::tempdir().unwrap();
    let (machine, chip) = Machine::with_chip();
    for use_ in [KeyUse::Host, KeyUse::Root] {
        let pem = dir.path().join(format!("{use_:?}.pem"));
        let made = load_or_create_in(&machine, &pem, use_).unwrap();
        assert_eq!(made.kept.store, Store::TpmSealed);
        assert!(made.pkcs8.is_some());
        assert!(!pem.exists());
    }
    assert!(chip.held.lock().unwrap().is_empty());
}

/// A key that was a file before moves into the store the first time it is
/// loaded, and it is the same key: the fingerprint the fleet's roster
/// names does not change, and the file is gone.
#[test]
fn a_key_in_a_file_moves_to_the_store_and_stays_the_same_key() {
    let dir = tempfile::tempdir().unwrap();
    let pem = key_in(&dir);
    let before = load_or_create_in(&Machine::bare(), &pem, KeyUse::Device).unwrap();
    assert_eq!(before.kept.store, Store::File);
    assert!(pem.exists());

    let (machine, _chip) = Machine::with_chip();
    let moved = load_in(&machine, &pem, KeyUse::Device).unwrap().unwrap();
    assert_eq!(moved.point, before.point);
    // Hardware takes in no key it did not make: sealed, not held.
    assert_eq!(moved.kept.store, Store::TpmSealed);
    assert!(
        !pem.exists(),
        "the file is removed once the store has the key"
    );
    assert_eq!(public_at(&pem), Some(before.point));
    let again = load_or_create_in(&machine, &pem, KeyUse::Device).unwrap();
    assert_eq!(again.point, before.point);
    assert_eq!(again.kept.store, Store::TpmSealed);
    // And it signs as the same key.
    let signature = again.signer.sign(b"a roster").unwrap();
    ring::signature::UnparsedPublicKey::new(
        &ring::signature::ECDSA_P256_SHA256_FIXED,
        &before.point,
    )
    .verify(b"a roster", &signature)
    .unwrap();
}

/// With no store the key is a file only its owner can read, as it always
/// was, and the reason is kept to show.
#[test]
fn with_no_store_the_key_is_a_private_file_and_the_reason_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let pem = key_in(&dir);
    let (machine, chip) = Machine::with_chip();
    chip.broken.store(true, Ordering::SeqCst);
    let made = load_or_create_in(&machine, &pem, KeyUse::Device).unwrap();
    assert_eq!(made.kept.store, Store::File);
    assert!(pem.exists() && !note_path(&pem).exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&pem).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // (The reason is dropped when files were asked for, which a test run
    // under the stand-in guard is.)
    if !System::files_only() {
        assert!(
            made.kept
                .why
                .unwrap()
                .contains("the pretend chip is not there")
        );
    }
    // It stays the same key while the store is away, and moves when the
    // store is back.
    let again = load_or_create_in(&machine, &pem, KeyUse::Device).unwrap();
    assert_eq!((again.point, again.kept.store), (made.point, Store::File));
    chip.broken.store(false, Ordering::SeqCst);
    let moved = load_or_create_in(&machine, &pem, KeyUse::Device).unwrap();
    assert_eq!(
        (moved.point, moved.kept.store),
        (made.point, Store::TpmSealed)
    );
}

/// A store that no longer has the key (the folder was restored onto
/// another computer, the chip was cleared) is an error that says so. It
/// is never answered with a new key, which would be a new identity under
/// the old name.
#[test]
fn a_key_its_store_lost_is_an_error_and_never_a_new_key() {
    let dir = tempfile::tempdir().unwrap();
    let (machine, _chip) = Machine::with_chip();
    let (device, host) = (dir.path().join("device.pem"), dir.path().join("host.pem"));
    load_or_create_in(&machine, &device, KeyUse::Device).unwrap();
    load_or_create_in(&machine, &host, KeyUse::Host).unwrap();
    let notes = [note_path(&device), note_path(&host)].map(|p| fs::read(p).unwrap());

    let (elsewhere, other_chip) = Machine::with_chip();
    for (pem, use_) in [(&device, KeyUse::Device), (&host, KeyUse::Host)] {
        assert!(matches!(
            load_or_create_in(&elsewhere, pem, use_),
            Err(KeyError::Unopened { .. })
        ));
        assert!(matches!(
            load_in(&elsewhere, pem, use_),
            Err(KeyError::Unopened { .. })
        ));
        assert!(!pem.exists());
    }
    assert!(
        other_chip.held.lock().unwrap().is_empty(),
        "no key was made"
    );
    assert!(other_chip.sealed.lock().unwrap().is_empty());
    assert_eq!(
        [note_path(&device), note_path(&host)].map(|p| fs::read(p).unwrap()),
        notes,
        "the notes are left as they were"
    );
    // A machine with no such store at all says so too.
    assert!(matches!(
        load_or_create_in(&Machine::bare(), &device, KeyUse::Device),
        Err(KeyError::Unopened { .. })
    ));
}

/// The note's public half is what the fleet knows this device by. A store
/// that answers with another key than the note names is refused.
#[test]
fn a_store_that_answers_with_another_key_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let pem = key_in(&dir);
    let (machine, _chip) = Machine::with_chip();
    load_or_create_in(&machine, &pem, KeyUse::Device).unwrap();
    let other = Software::from_pkcs8(&generate_pkcs8()).unwrap().point();
    let mut note = read_note(&note_path(&pem)).unwrap().unwrap();
    note.public = B64.encode(other);
    write_note(&note_path(&pem), &note).unwrap();
    assert!(matches!(
        load_or_create_in(&machine, &pem, KeyUse::Device),
        Err(KeyError::Unopened { .. })
    ));
}

/// A move that stopped after the note was written is finished the next
/// time: the file goes. A file holding some other key beside a note is
/// not chosen between.
#[test]
fn an_interrupted_move_is_finished_and_two_keys_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let pem = key_in(&dir);
    let (machine, _chip) = Machine::with_chip();
    let made = load_or_create_in(&machine, &pem, KeyUse::Host).unwrap();
    let der = made.pkcs8.clone().unwrap();
    fs::write(&pem, pem_of(&der)).unwrap();
    let again = load_or_create_in(&machine, &pem, KeyUse::Host).unwrap();
    assert_eq!(again.point, made.point);
    assert!(!pem.exists());

    fs::write(&pem, pem_of(&generate_pkcs8())).unwrap();
    assert!(matches!(
        load_or_create_in(&machine, &pem, KeyUse::Host),
        Err(KeyError::Two { .. })
    ));
}

/// Keeping a key this device was handed replaces the one it kept, in the
/// store too, and forgetting a key leaves nothing of it anywhere.
#[test]
fn a_key_handed_over_replaces_the_old_one_and_a_forgotten_key_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let (machine, chip) = Machine::with_chip();
    let first = generate_pkcs8();
    let second = generate_pkcs8();
    save_in(&machine, &pem, KeyUse::Root, &first, Unasked::Keep).unwrap();
    assert_eq!(
        save_in(&machine, &pem, KeyUse::Root, &second, Unasked::Keep)
            .unwrap()
            .store,
        Store::TpmSealed
    );
    assert_eq!(
        chip.sealed.lock().unwrap().len(),
        1,
        "the replaced key left the store"
    );
    let kept = load_in(&machine, &pem, KeyUse::Root).unwrap().unwrap();
    assert_eq!(kept.pkcs8.unwrap().as_slice(), second.as_slice());

    forget_in(&machine, &pem).unwrap();
    assert!(chip.sealed.lock().unwrap().is_empty());
    assert!(!exists(&pem));
    assert!(load_in(&machine, &pem, KeyUse::Root).unwrap().is_none());
}

/// On the only admin device the old key is the fleet: a write that fails
/// while it is being replaced leaves it there and usable, in a store and
/// in a file, and leaves nothing of the new one behind.
#[test]
fn a_failed_write_leaves_the_old_key_usable() {
    // A folder where the new note or file is written first makes that
    // write fail, for any account and on any system.
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let (machine, chip) = Machine::with_chip();
    let old = generate_pkcs8();
    save_in(&machine, &pem, KeyUse::Root, &old, Unasked::Keep).unwrap();
    let blocked = pem.with_extension("json.new");
    fs::create_dir(&blocked).unwrap();
    assert!(
        save_in(
            &machine,
            &pem,
            KeyUse::Root,
            &generate_pkcs8(),
            Unasked::Keep
        )
        .is_err()
    );
    let kept = load_in(&machine, &pem, KeyUse::Root).unwrap().unwrap();
    assert_eq!(kept.pkcs8.unwrap().as_slice(), old.as_slice());
    assert_eq!(
        chip.sealed.lock().unwrap().len(),
        1,
        "the new key's entry was taken back"
    );
    fs::remove_dir(&blocked).unwrap();

    // No store: the old key is a file, and stays one.
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let bare = Machine::bare();
    let old = generate_pkcs8();
    save_in(&bare, &pem, KeyUse::Root, &old, Unasked::Keep).unwrap();
    fs::create_dir(pem.with_extension("pem.new")).unwrap();
    assert!(save_in(&bare, &pem, KeyUse::Root, &generate_pkcs8(), Unasked::Keep).is_err());
    let kept = load_in(&bare, &pem, KeyUse::Root).unwrap().unwrap();
    assert_eq!(kept.pkcs8.unwrap().as_slice(), old.as_slice());

    // A key in a store, replaced where no store will take the new one:
    // the failed file write leaves the note and its entry.
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let (machine, chip) = Machine::with_chip();
    let old = generate_pkcs8();
    save_in(&machine, &pem, KeyUse::Root, &old, Unasked::Keep).unwrap();
    chip.broken.store(true, Ordering::SeqCst);
    fs::create_dir(pem.with_extension("pem.new")).unwrap();
    assert!(
        save_in(
            &machine,
            &pem,
            KeyUse::Root,
            &generate_pkcs8(),
            Unasked::Keep
        )
        .is_err()
    );
    let kept = load_in(&machine, &pem, KeyUse::Root).unwrap().unwrap();
    assert_eq!(kept.pkcs8.unwrap().as_slice(), old.as_slice());
}

/// The decision the root key's protection is: a key kept behind a
/// passphrase gives no signature to a program that cannot ask its
/// person, none to one that asks and gets the wrong answer, and one to
/// the person who knows it. Nothing kept anywhere holds the key in the
/// clear.
#[test]
fn the_root_key_signs_only_for_the_person_who_knows_its_passphrase() {
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let chip = Arc::new(Chip::default());
    let key = generate_pkcs8();
    let point = Software::from_pkcs8(&key).unwrap().point();

    let owner = Person::typing(&[Some("correct horse battery")]);
    let kept = save_in(
        &Machine::on(&chip, Asking::Somebody(owner.clone())),
        &pem,
        KeyUse::Root,
        &key,
        Unasked::Refuse,
    )
    .unwrap();
    assert_eq!(owner.asked(), [choose(false)]);
    assert_eq!(kept.store, Store::TpmSealed);
    assert_eq!(presence_at(&pem), Some(Presence::Passphrase));
    presence::done_at(&note_path(&pem));
    // What the store holds and what the note holds are not the key.
    let stored = chip
        .sealed
        .lock()
        .unwrap()
        .values()
        .next()
        .cloned()
        .unwrap();
    assert_ne!(stored, key);
    let note = fs::read_to_string(note_path(&pem)).unwrap();
    assert!(!note.contains(&B64.encode(&key)));
    assert!(!pem.exists());

    // A program that can ask nobody (an agent's own `pace`, a host).
    for asking in [Asking::Nobody, Asking::Off] {
        assert!(matches!(
            load_in(&Machine::on(&chip, asking), &pem, KeyUse::Root),
            Err(KeyError::NobodyToAsk)
        ));
    }
    // Someone who is asked and does not know it: three tries, no key.
    let guesser = Person::typing(&[Some("password"), Some(""), Some("correct horse")]);
    assert!(matches!(
        load_in(
            &Machine::on(&chip, Asking::Somebody(guesser.clone())),
            &pem,
            KeyUse::Root
        ),
        Err(KeyError::Declined(_))
    ));
    assert_eq!(guesser.asked(), [open(false), open(true), open(true)]);
    // Someone who is asked and walks away.
    let absent = Person::typing(&[None]);
    assert!(matches!(
        load_in(
            &Machine::on(&chip, Asking::Somebody(absent)),
            &pem,
            KeyUse::Root
        ),
        Err(KeyError::Declined(_))
    ));
    // Its public half is known all the while, and nothing was asked for it.
    assert_eq!(public_at(&pem), Some(point));

    // The person.
    let owner = Person::typing(&[Some("correct horse battery")]);
    let machine = Machine::on(&chip, Asking::Somebody(owner.clone()));
    let opened = load_in(&machine, &pem, KeyUse::Root).unwrap().unwrap();
    assert_eq!(opened.pkcs8.unwrap().as_slice(), key.as_slice());
    // One answer covers one change, which may read the key again...
    assert!(load_in(&machine, &pem, KeyUse::Root).unwrap().is_some());
    assert_eq!(owner.asked().len(), 1);
    // ...and when the change is done, the next one asks again.
    presence::done_at(&note_path(&pem));
    assert!(matches!(
        load_in(&machine, &pem, KeyUse::Root),
        Err(KeyError::Declined(_))
    ));
    assert_eq!(owner.asked().len(), 2);
}

/// With no store at all the passphrase still stands: the note holds the
/// key encrypted, and the key bound to its public half.
#[test]
fn a_passphrase_protects_the_root_key_where_there_is_no_store() {
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let key = generate_pkcs8();
    let ask = |answers: &[Option<&'static str>]| Machine {
        asking: Asking::Somebody(Person::typing(answers)),
        ..Machine::bare()
    };
    let kept = save_in(
        &ask(&[Some("tide pool waves")]),
        &pem,
        KeyUse::Root,
        &key,
        Unasked::Keep,
    )
    .unwrap();
    assert_eq!(kept.store, Store::Passphrase);
    presence::done_at(&note_path(&pem));
    assert!(
        !fs::read_to_string(note_path(&pem))
            .unwrap()
            .contains(&B64.encode(&key))
    );
    assert!(matches!(
        load_in(&Machine::bare(), &pem, KeyUse::Root),
        Err(KeyError::NobodyToAsk)
    ));
    let opened = load_in(&ask(&[Some("tide pool waves")]), &pem, KeyUse::Root)
        .unwrap()
        .unwrap();
    assert_eq!(opened.pkcs8.unwrap().as_slice(), key.as_slice());
    presence::done_at(&note_path(&pem));
    // A note edited to name another key's public half opens nothing.
    let mut note = read_note(&note_path(&pem)).unwrap().unwrap();
    note.public = B64.encode(Software::from_pkcs8(&generate_pkcs8()).unwrap().point());
    write_note(&note_path(&pem), &note).unwrap();
    assert!(matches!(
        load_in(&ask(&[Some("tide pool waves"), None]), &pem, KeyUse::Root),
        Err(KeyError::Declined(_))
    ));
}

/// A root key another device hands over is refused by a program that
/// cannot ask how to protect it (a host taking `pace admin add`): nothing
/// is kept, and whatever was there before stays. A key made on a device
/// with nobody at it is kept, unprotected, and says so. Where keys are
/// kept as files on purpose, nothing is asked or refused.
#[test]
fn a_root_key_is_not_taken_unprotected_from_another_device() {
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let chip = Arc::new(Chip::default());
    let key = generate_pkcs8();
    let nobody = Machine::on(&chip, Asking::Nobody);
    assert!(matches!(
        save_in(&nobody, &pem, KeyUse::Root, &key, Unasked::Refuse),
        Err(KeyError::Unasked)
    ));
    assert!(!exists(&pem));
    assert!(chip.sealed.lock().unwrap().is_empty());

    // Made here, with nobody to ask: kept, and known to sign unasked.
    save_in(&nobody, &pem, KeyUse::Root, &key, Unasked::Keep).unwrap();
    assert_eq!(presence_at(&pem), Some(Presence::Unasked));
    // A second key handed over later is still refused, and the first stays.
    assert!(matches!(
        save_in(
            &nobody,
            &pem,
            KeyUse::Root,
            &generate_pkcs8(),
            Unasked::Refuse
        ),
        Err(KeyError::Unasked)
    ));
    let still = load_in(&nobody, &pem, KeyUse::Root).unwrap().unwrap();
    assert_eq!(still.pkcs8.unwrap().as_slice(), key.as_slice());

    // The person declining to choose keeps nothing either.
    let other = dir.path().join("other.pem");
    let walks_away = Machine::on(&chip, Asking::Somebody(Person::typing(&[None])));
    assert!(matches!(
        save_in(&walks_away, &other, KeyUse::Root, &key, Unasked::Keep),
        Err(KeyError::Declined(_))
    ));
    assert!(!exists(&other));
    // An empty answer is their choice of no passphrase.
    let chooses_none = Machine::on(&chip, Asking::Somebody(Person::typing(&[Some("")])));
    save_in(&chooses_none, &other, KeyUse::Root, &key, Unasked::Refuse).unwrap();
    assert_eq!(presence_at(&other), Some(Presence::Unasked));

    // Keys kept as files on purpose (a stand-in machine, a test).
    let files = dir.path().join("files.pem");
    save_in(
        &Machine::bare(),
        &files,
        KeyUse::Root,
        &key,
        Unasked::Refuse,
    )
    .unwrap();
    assert!(files.exists());
}

/// A device offered the fleet's key (Make Admin on an admin device)
/// fetches it in whatever program next takes the roster. One that could
/// not keep it behind its person does not fetch it at all: the offer
/// stays for a program that can ask. An agent's own `pace status --sync`, with
/// no terminal, is such a program. One that can ask does so before the
/// key is fetched, and the answer is the one the key is kept with.
#[test]
fn an_offered_root_key_is_fetched_only_by_a_program_that_can_protect_it() {
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let chip = Arc::new(Chip::default());
    let key = generate_pkcs8();
    // No terminal, no app, and a system that asks nobody by itself.
    let nobody = Machine::on(&chip, Asking::Nobody);
    assert!(matches!(
        prepare_root_in(&nobody, &pem),
        Err(KeyError::Unasked)
    ));
    // A person who declines: nothing is fetched either.
    let declines = Machine::on(&chip, Asking::Somebody(Person::typing(&[None])));
    assert!(matches!(
        prepare_root_in(&declines, &pem),
        Err(KeyError::Declined(_))
    ));
    // A new fleet's key: a program that can ask nobody goes on, and a
    // person who declines makes no fleet.
    prepare_new_root_in(&nobody, &pem).unwrap();
    let declines = Machine::on(&chip, Asking::Somebody(Person::typing(&[None])));
    assert!(matches!(
        prepare_new_root_in(&declines, &pem),
        Err(KeyError::Declined(_))
    ));
    // A system that asks by itself, from a program started at its screen
    // (nothing to ask now); and the same system from one that was not.
    let system = Machine {
        system_asks: true,
        ..Machine::on(&chip, Asking::Nobody)
    };
    prepare_root_in(&system, &pem).unwrap();
    chip.no_screen.store(true, Ordering::SeqCst);
    assert!(matches!(
        prepare_root_in(&system, &pem),
        Err(KeyError::Unasked)
    ));
    // Keys kept as files on purpose: as before the stores.
    prepare_root_in(&Machine::bare(), &pem).unwrap();
    // Nothing was kept or made by any of that.
    assert!(chip.sealed.lock().unwrap().is_empty() && !exists(&pem));

    // A program that can ask: asked once, before the key is there, and
    // the key that then arrives is kept with that answer.
    let person = Person::typing(&[Some("asked first")]);
    let asks = Machine::on(&chip, Asking::Somebody(person.clone()));
    prepare_root_in(&asks, &pem).unwrap();
    assert_eq!(person.asked(), [choose(true)]);
    save_in(&asks, &pem, KeyUse::Root, &key, Unasked::Refuse).unwrap();
    assert_eq!(person.asked(), [choose(true)], "not asked a second time");
    assert_eq!(presence_at(&pem), Some(Presence::Passphrase));
    presence::done_at(&note_path(&pem));
    let opens = Machine::on(
        &chip,
        Asking::Somebody(Person::typing(&[Some("asked first")])),
    );
    let opened = load_in(&opens, &pem, KeyUse::Root).unwrap().unwrap();
    assert_eq!(opened.pkcs8.unwrap().as_slice(), key.as_slice());
    presence::done_at(&note_path(&pem));
}

/// Where the system can ask for the person itself, the root key goes
/// there before any passphrase is thought of, even in a program that can
/// ask nobody, and it opens only while the person is there.
#[test]
fn a_system_that_asks_for_the_person_takes_the_root_key_first() {
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let chip = Arc::new(Chip::default());
    let key = generate_pkcs8();
    let machine = Machine {
        system_asks: true,
        ..Machine::on(&chip, Asking::Nobody)
    };
    let kept = save_in(&machine, &pem, KeyUse::Root, &key, Unasked::Refuse).unwrap();
    assert_eq!(kept.store, Store::KeychainPresence);
    assert_eq!(
        presence_at(&pem),
        Some(Presence::System(Store::KeychainPresence))
    );
    assert!(presence_at(&pem).unwrap().holds());
    assert!(matches!(
        load_in(&machine, &pem, KeyUse::Root),
        Err(KeyError::Unopened { .. })
    ));
    chip.person.store(true, Ordering::SeqCst);
    // The system's own question says what the key is wanted for.
    let opened = load_root_in(&machine, &pem, "remove studio from your fleet")
        .unwrap()
        .unwrap();
    assert_eq!(opened.pkcs8.unwrap().as_slice(), key.as_slice());
    assert_eq!(
        *chip.told.lock().unwrap(),
        ["remove studio from your fleet"]
    );
    presence::done_at(&note_path(&pem));
    // No other key is ever offered that store, or asked about.
    for use_ in [KeyUse::Device, KeyUse::Host] {
        let made = load_or_create_in(&machine, &dir.path().join(format!("{use_:?}.pem")), use_);
        assert!(!made.unwrap().kept.store.asks());
    }
}

/// A key kept where nobody could be asked is put behind its person
/// later (`pace admin protect`), and a passphrase is changed the same way,
/// which takes the old one.
#[test]
fn a_root_key_is_put_behind_its_person_afterwards() {
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let chip = Arc::new(Chip::default());
    let key = generate_pkcs8();
    save_in(
        &Machine::on(&chip, Asking::Nobody),
        &pem,
        KeyUse::Root,
        &key,
        Unasked::Keep,
    )
    .unwrap();
    assert_eq!(presence_at(&pem), Some(Presence::Unasked));

    let person = Person::typing(&[
        Some("first passphrase"),
        Some("first passphrase"),
        Some("second passphrase"),
    ]);
    let machine = Machine::on(&chip, Asking::Somebody(person.clone()));
    protect_in(&machine, &pem).unwrap();
    assert_eq!(presence_at(&pem), Some(Presence::Passphrase));
    assert_eq!(
        chip.sealed.lock().unwrap().len(),
        1,
        "the unprotected copy is gone"
    );
    protect_in(&machine, &pem).unwrap();
    assert_eq!(
        person.asked(),
        [
            choose(false),
            Ask::Open {
                wrong: false,
                to: PROTECT.to_owned(),
                impact: KeyImpact::Sensitive,
            },
            choose(false)
        ]
    );
    let now = Machine::on(
        &chip,
        Asking::Somebody(Person::typing(&[Some("second passphrase")])),
    );
    let opened = load_in(&now, &pem, KeyUse::Root).unwrap().unwrap();
    assert_eq!(opened.pkcs8.unwrap().as_slice(), key.as_slice());
    presence::done_at(&note_path(&pem));
}

/// One answer covers one change. The question names the change the key
/// is opened for, the answer opens the key again for that change and for
/// no other, and what the device does by itself rides on a change in
/// progress but never asks.
#[test]
fn an_answer_opens_the_key_for_the_change_it_was_given_for_only() {
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let chip = Arc::new(Chip::default());
    let key = generate_pkcs8();
    let secret = "the same one each time";
    let person = Person::typing(&[Some(secret), Some(secret), Some(secret), None]);
    let machine = Machine::on(&chip, Asking::Somebody(person.clone()));
    save_in(&machine, &pem, KeyUse::Root, &key, Unasked::Refuse).unwrap();
    presence::done_at(&note_path(&pem));
    let asked_to = |n: usize| match &person.asked()[n] {
        Ask::Open { to, .. } => to.clone(),
        other => panic!("{other:?}"),
    };

    // Nothing of the device's own opens a key nobody has opened.
    assert!(load_root_unasked_in(&machine, &pem).unwrap().is_none());
    assert_eq!(person.asked().len(), 1, "and it asked nobody");

    let remove = "remove studio from your fleet";
    assert!(load_root_in(&machine, &pem, remove).unwrap().is_some());
    assert_eq!(asked_to(1), remove);
    // The same change reads the key again, and the device's own work
    // rides on it, without a question.
    assert!(load_root_in(&machine, &pem, remove).unwrap().is_some());
    assert!(load_root_unasked_in(&machine, &pem).unwrap().is_some());
    assert_eq!(person.asked().len(), 2);
    // Another change, started while that one has the key open, asks for
    // itself. What names it is one line, whatever a name in it holds.
    let add = "add a laptop\nto your fleet";
    assert!(load_root_in(&machine, &pem, add).unwrap().is_some());
    assert_eq!(asked_to(2), "add a laptop to your fleet");
    // Done: the next change asks, and here the person has walked away.
    presence::done_at(&note_path(&pem));
    assert!(load_root_unasked_in(&machine, &pem).unwrap().is_none());
    assert!(matches!(
        load_root_in(&machine, &pem, remove),
        Err(KeyError::Declined(_))
    ));
    assert_eq!(person.asked().len(), 4);
}

/// A passphrase a program could guess in an afternoon is not taken: the
/// encrypted key is in reach of anything running as its owner, which can
/// guess at it for as long as it likes. The person is told why and asked
/// again, and a device they give nothing better keeps nothing.
#[test]
fn a_passphrase_too_short_to_stand_is_not_taken() {
    assert_eq!(weak("123456789"), Some(Weak::Short));
    assert_eq!(weak("aaaaaaaaaaaaaaaa"), Some(Weak::Repeats));
    assert_eq!(weak("abababababab"), Some(Weak::Repeats));
    assert_eq!(weak("ten chars!"), None);
    for rule in [Weak::Short, Weak::Repeats] {
        let n = if rule == Weak::Short {
            SHORTEST
        } else {
            DIFFERENT
        };
        assert!(rule.says().contains(&n.to_string()), "{}", rule.says());
    }

    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("root-key.pem");
    let chip = Arc::new(Chip::default());
    let key = generate_pkcs8();
    let person = Person::typing(&[Some("1234"), Some("zzzzzzzzzzzz"), Some("long enough now")]);
    save_in(
        &Machine::on(&chip, Asking::Somebody(person.clone())),
        &pem,
        KeyUse::Root,
        &key,
        Unasked::Refuse,
    )
    .unwrap();
    let again = |weak| Ask::Choose {
        offered: false,
        weak: Some(weak),
    };
    assert_eq!(
        person.asked(),
        [choose(false), again(Weak::Short), again(Weak::Repeats)]
    );
    presence::done_at(&note_path(&pem));
    let opens = Machine::on(
        &chip,
        Asking::Somebody(Person::typing(&[Some("long enough now")])),
    );
    assert!(load_in(&opens, &pem, KeyUse::Root).unwrap().is_some());
    presence::done_at(&note_path(&pem));

    // Never one that is too weak, however often it is offered; and the
    // same before a key that has not arrived yet.
    let other = dir.path().join("other.pem");
    let insists = || {
        Machine::on(
            &chip,
            Asking::Somebody(Person::typing(&[Some("pin"), Some("pin"), Some("pin")])),
        )
    };
    assert!(matches!(
        save_in(&insists(), &other, KeyUse::Root, &key, Unasked::Keep),
        Err(KeyError::Declined(_))
    ));
    assert!(matches!(
        prepare_root_in(&insists(), &other),
        Err(KeyError::Declined(_))
    ));
    assert!(!exists(&other));
}

/// A store that can ask a person for a password (a keyring, a Keychain)
/// is offered only keys a person is there for. A host's key is never
/// put there: a host waiting for a password after a
/// restart is a computer nobody can reach.
#[test]
fn a_key_used_with_nobody_there_never_goes_where_a_person_must_unlock() {
    let asks = |store: Store| matches!(store, Store::SecretService | Store::Keychain);
    assert!(!KeyUse::Host.attended());
    let offered = System::sealing_stores(KeyUse::Host, Path::new("/nowhere/key.pem"));
    assert!(!offered.iter().any(|s| asks(*s)), "{offered:?}");
    // And a key that must move is never offered a store that holds.
    for use_ in [KeyUse::Host, KeyUse::Root] {
        assert!(System::holding_stores(use_).is_empty());
    }
    // A device's key may be held in hardware where the system has any.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    assert!(
        System::holding_stores(KeyUse::Device)
            .iter()
            .all(|s| s.held())
    );
}

/// The signature form TLS and X.509 carry, made from the fixed form every
/// store gives: checked by the verifier a peer would use.
#[test]
fn a_fixed_signature_becomes_the_der_a_peer_verifies() {
    let key = Software::from_pkcs8(&generate_pkcs8()).unwrap();
    for i in 0..64u8 {
        let message = [i; 9];
        let der = crate::der_signature(&key.sign(&message).unwrap());
        ring::signature::UnparsedPublicKey::new(
            &ring::signature::ECDSA_P256_SHA256_ASN1,
            key.point(),
        )
        .verify(&message, &der)
        .unwrap();
    }
    // And back, as a store that signs in DER is read.
    for i in 0..64u8 {
        let fixed = key.sign(&[i; 5]).unwrap();
        assert_eq!(
            crate::identity::fixed_signature(&crate::der_signature(&fixed)),
            Some(fixed)
        );
    }
    assert_eq!(
        crate::identity::fixed_signature(&[0x30, 0x03, 0x02, 0x01]),
        None
    );
    // Leading zeros and a high first bit are the cases the encoding has.
    let mut fixed = [0u8; 64];
    fixed[31] = 1;
    fixed[32] = 0x80;
    assert_eq!(
        crate::der_signature(&fixed)[..7],
        [0x30, 0x26, 0x02, 0x01, 0x01, 0x02, 0x21]
    );
}

/// The lock beside a key is never a link followed: a folder another
/// account writes could otherwise make a program with more rights create a
/// file wherever that account chose.
#[cfg(unix)]
#[test]
fn a_link_at_the_locks_name_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let pem = key_in(&dir);
    load_or_create_in(&Machine::bare(), &pem, KeyUse::Host).unwrap();
    assert!(pem.exists());
    let elsewhere = dir.path().join("elsewhere");
    let lock = pem.with_extension("lock");
    let _ = fs::remove_file(&lock);
    std::os::unix::fs::symlink(&elsewhere, &lock).unwrap();
    let opened = load_in(&Machine::bare(), &pem, KeyUse::Host).unwrap();
    assert!(opened.is_some(), "the key still opens, without a lock");
    assert!(
        !elsewhere.exists(),
        "nothing was made where the link points"
    );
}
