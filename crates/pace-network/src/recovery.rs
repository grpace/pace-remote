//! The recovery code, and replacing the fleet's root key with it.
//!
//! The root key lives on the admin devices, so it can be
//! lost with them, or stolen with one. The **recovery code** is the one
//! thing above it: a secret shown once and kept off every device (printed,
//! or in a password manager). Its key signs **successions**, statements
//! that name the fleet's root key from now on, and nothing else. Every
//! device pins the recovery key the first time a roster it accepts
//! carries one, and from then on:
//!
//! - only the recovery key names a new root key, or a new recovery key;
//! - the root key can do neither, so whoever holds a stolen root key
//!   cannot replace it first, undo a replacement, or swap the code.
//!
//! The chain of successions travels inside the roster
//! ([`crate::fleet::Roster::succession`]), so every way a roster reaches
//! a device carries it, and a device that was off follows when any
//! member next reaches it. [`follow`] is the one rule for taking a chain.

use crate::{
    Fingerprint, NetError,
    fleet::{FleetError, RootKey, RootPublic},
};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

/// Prefixed to a succession's bytes before the recovery key signs them.
pub const SUCCESSION_CONTEXT: &[u8] = b"paceremote succession v1\0";
/// Prefixed to the first succession's bytes before the root key signs
/// them: the root key's word that this is the fleet's recovery key.
pub const SET_CONTEXT: &[u8] = b"paceremote recovery set v1\0";
/// Prefixed to a recovery proof's bytes ([`RecoveryKey::proof`]).
pub const PROOF_CONTEXT: &[u8] = b"paceremote recover v1\0";
/// The TLS exporter label a recovery proof is bound to.
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-paceremote-recover";
/// Hashed with the code's secret to make the recovery key's seed.
const SEED_CONTEXT: &[u8] = b"paceremote recovery key v1\0";
/// Hashed with the code's secret to make its check.
const CHECK_CONTEXT: &[u8] = b"paceremote recovery code\0";

/// Crockford's base32: no I, L, O or U to misread.
const BASE32: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// The secret bytes of a code: 144 bits.
const SECRET_LEN: usize = 18;

fn malformed(e: impl fmt::Display) -> FleetError {
    FleetError::Malformed(e.to_string())
}

/// Why a typed recovery code was not taken.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CodeError {
    #[error(
        "a recovery code is 32 letters and digits, in eight groups of four (xxxx-xxxx-...); \
         this has {0}"
    )]
    Length(usize),
    #[error("a recovery code has no '{0}' in it")]
    Character(char),
    #[error("the recovery code has a typo: its check doesn't match")]
    Check,
}

/// The recovery code: 144 random bits and a check, as 32 characters in
/// eight groups of four. Shown once, kept by the person, never stored by
/// any program. Its `Debug` says nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct RecoveryCode([u8; SECRET_LEN]);

impl fmt::Debug for RecoveryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryCode(..)")
    }
}

/// The secret is cleared when the code is let go. Best effort: the
/// characters shown or typed pass through other memory.
impl Drop for RecoveryCode {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

impl RecoveryCode {
    /// A new recovery code.
    pub fn generate() -> Result<Self, FleetError> {
        let mut secret = [0u8; SECRET_LEN];
        SystemRandom::new()
            .fill(&mut secret)
            .map_err(|_| malformed("can't make a random recovery code"))?;
        Ok(Self(secret))
    }

    /// For the protocol's examples and tests only.
    pub fn from_secret(secret: [u8; SECRET_LEN]) -> Self {
        Self(secret)
    }

    fn check(secret: &[u8; SECRET_LEN]) -> [u8; 2] {
        let mut h = Sha256::new();
        h.update(CHECK_CONTEXT);
        h.update(secret);
        let d = h.finalize();
        [d[0], d[1]]
    }

    /// Reads a code as a person typed it: any case, with or without the
    /// hyphens, `o` read as `0` and `i` or `l` as `1`.
    pub fn parse(text: &str) -> Result<Self, CodeError> {
        let mut values = Vec::with_capacity(32);
        for c in text
            .chars()
            .filter(|c| !matches!(c, '-' | ' ' | '\n' | '\r' | '\t'))
        {
            let lower = match c.to_ascii_lowercase() {
                'o' => '0',
                'i' | 'l' => '1',
                c => c,
            };
            let v = BASE32
                .iter()
                .position(|&b| b as char == lower)
                .ok_or(CodeError::Character(c))?;
            values.push(v as u8);
        }
        if values.len() != 32 {
            return Err(CodeError::Length(values.len()));
        }
        let mut bytes = [0u8; SECRET_LEN + 2];
        let (mut bits, mut nbits, mut at) = (0u32, 0, 0);
        for v in values {
            bits = (bits << 5) | u32::from(v);
            nbits += 5;
            if nbits >= 8 {
                nbits -= 8;
                bytes[at] = (bits >> nbits) as u8;
                at += 1;
            }
        }
        let secret: [u8; SECRET_LEN] = bytes[..SECRET_LEN].try_into().expect("18 bytes");
        if Self::check(&secret) != bytes[SECRET_LEN..] {
            return Err(CodeError::Check);
        }
        Ok(Self(secret))
    }

    /// The last group, which a person types back to show they kept the
    /// code before it is made the fleet's.
    pub fn last_group(&self) -> String {
        let text = self.to_string();
        text[text.len() - 4..].to_owned()
    }

    /// The signing key this code stands for.
    pub fn key(&self) -> RecoveryKey {
        let mut h = Sha256::new();
        h.update(SEED_CONTEXT);
        h.update(self.0);
        let seed = h.finalize();
        RecoveryKey(
            Ed25519KeyPair::from_seed_unchecked(&seed).expect("a 32-byte seed is always a key"),
        )
    }
}

/// The code as it is shown: `xxxx-xxxx-xxxx-xxxx-xxxx-xxxx-xxxx-xxxx`.
impl fmt::Display for RecoveryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut bytes = self.0.to_vec();
        bytes.extend_from_slice(&Self::check(&self.0));
        let mut chars = Vec::with_capacity(32);
        let (mut bits, mut nbits) = (0u32, 0);
        for b in bytes {
            bits = (bits << 8) | u32::from(b);
            nbits += 8;
            while nbits >= 5 {
                nbits -= 5;
                chars.push(BASE32[((bits >> nbits) & 31) as usize]);
            }
        }
        let groups: Vec<&str> = chars
            .chunks(4)
            .map(|g| std::str::from_utf8(g).expect("ASCII"))
            .collect();
        f.write_str(&groups.join("-"))
    }
}

/// The recovery key: Ed25519, made from the code each time it is typed.
pub struct RecoveryKey(Ed25519KeyPair);

impl RecoveryKey {
    /// Its public half, which a roster carries.
    pub fn public(&self) -> RecoveryPublic {
        RecoveryPublic(
            self.0
                .public_key()
                .as_ref()
                .try_into()
                .expect("an Ed25519 public key is 32 bytes"),
        )
    }

    fn sign(&self, context: &[u8], body: &[u8]) -> Vec<u8> {
        let mut message = context.to_vec();
        message.extend_from_slice(body);
        self.0.sign(&message).as_ref().to_vec()
    }

    /// Signs a statement that `root` is the fleet's root key from now on
    /// and `recovery` its recovery key, as number `seq` of the chain. The
    /// first of a chain (`seq` 1) is also signed by the root key it names
    /// ([`SignedSuccession::set_by`]).
    pub fn succeed(
        &self,
        seq: u64,
        root: &RootPublic,
        recovery: &RecoveryPublic,
        time: u64,
    ) -> SignedSuccession {
        let statement = serde_json::to_string(&Succession {
            seq,
            root: root.to_base64(),
            recovery: recovery.to_base64(),
            time,
        })
        .expect("a succession serializes");
        let signature = B64.encode(self.sign(SUCCESSION_CONTEXT, statement.as_bytes()));
        SignedSuccession {
            statement,
            signature,
            root_signature: None,
        }
    }

    /// Proof, for one connection, that the caller holds the recovery key:
    /// a signature over the connection's exporter value, the host's key
    /// and the caller's, so it passes for nothing on another connection,
    /// to another host or from another device.
    pub fn proof(&self, exporter: &[u8; 32], host: &Fingerprint, caller: &Fingerprint) -> Vec<u8> {
        self.sign(PROOF_CONTEXT, &proof_body(exporter, host, caller))
    }
}

fn proof_body(exporter: &[u8; 32], host: &Fingerprint, caller: &Fingerprint) -> Vec<u8> {
    let mut body = exporter.to_vec();
    body.extend_from_slice(host.as_bytes());
    body.extend_from_slice(caller.as_bytes());
    body
}

/// A connection's exporter value for a recovery proof.
pub fn exporter(conn: &quinn::Connection) -> Result<[u8; 32], NetError> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, EXPORTER_LABEL, b"")
        .map_err(|_| NetError::Tls("can't derive the connection's exporter value".into()))?;
    Ok(out)
}

/// The public half of the recovery key: 32 bytes, base64 where it travels.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RecoveryPublic([u8; 32]);

impl RecoveryPublic {
    /// Reads a public key from its base64, as a roster carries it.
    pub fn from_base64(text: &str) -> Result<Self, FleetError> {
        let bytes = B64.decode(text.trim()).map_err(malformed)?;
        Ok(Self(bytes.try_into().map_err(|_| {
            malformed("the recovery public key isn't 32 bytes")
        })?))
    }

    /// The key's base64, as a roster carries it.
    pub fn to_base64(&self) -> String {
        B64.encode(self.0)
    }

    fn verify(&self, context: &[u8], body: &[u8], signature: &[u8]) -> bool {
        let mut message = context.to_vec();
        message.extend_from_slice(body);
        UnparsedPublicKey::new(&ED25519, &self.0)
            .verify(&message, signature)
            .is_ok()
    }

    /// Whether `proof` is this key's signature for this connection
    /// ([`RecoveryKey::proof`]).
    pub fn check_proof(
        &self,
        exporter: &[u8; 32],
        host: &Fingerprint,
        caller: &Fingerprint,
        proof: &[u8],
    ) -> bool {
        self.verify(PROOF_CONTEXT, &proof_body(exporter, host, caller), proof)
    }
}

impl fmt::Debug for RecoveryPublic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RecoveryPublic({})", self.to_base64())
    }
}

/// What a succession says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Succession {
    /// Its place in the chain, from 1.
    pub seq: u64,
    /// The fleet's root public key from now on, base64.
    pub root: String,
    /// The fleet's recovery public key from now on, base64: the one that
    /// signs the next succession.
    pub recovery: String,
    /// When it was signed, seconds since the Unix epoch. For people.
    pub time: u64,
}

/// A [`Succession`] as signed: its JSON text exactly as signed, and the
/// signature over it by the recovery key that held before it (for the
/// first, by the recovery key it names).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedSuccession {
    pub statement: String,
    pub signature: String,
    /// On the first of a chain only: the signature of the root key it
    /// names, over [`SET_CONTEXT`] and the statement. It is the root key's
    /// word that this recovery key is the fleet's, which a device that
    /// has pinned none yet needs before it pins this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_signature: Option<String>,
}

impl SignedSuccession {
    /// What it says, unchecked.
    pub fn claimed(&self) -> Result<Succession, FleetError> {
        serde_json::from_str(&self.statement).map_err(malformed)
    }

    /// Whether this is the same statement as `other`: the same words,
    /// signed by the same recovery key. The root key's signature
    /// ([`Self::root_signature`]) is left out of the comparison, because
    /// ECDSA is randomized: signing one statement twice gives two
    /// different signatures, and a chain that differs only there says
    /// exactly the same thing. Comparing whole documents instead would let
    /// whoever holds a root key mint a byte-different copy of the owner's
    /// own first statement, give it to a computer that has pinned no chain
    /// yet, and leave that computer refusing every roster the owner's
    /// recovery code signs afterwards.
    ///
    /// The recovery key's own signature is part of the comparison: Ed25519
    /// is deterministic, so an honest signer always produces the same
    /// bytes, and keeping it means a statement this device verified is
    /// never replaced by one it has not.
    fn same(&self, other: &Self) -> bool {
        self.statement == other.statement && self.signature == other.signature
    }

    /// Adds the root key's signature, making this the first of a chain.
    pub fn set_by(mut self, root: &RootKey) -> Result<Self, FleetError> {
        let signature = root.sign_bytes(SET_CONTEXT, self.statement.as_bytes())?;
        self.root_signature = Some(B64.encode(signature));
        Ok(self)
    }
}

/// Whether `chain` begins with `prefix`, statement for statement
/// (`SignedSuccession::same`).
pub(crate) fn begins_with(chain: &[SignedSuccession], prefix: &[SignedSuccession]) -> bool {
    chain.len() >= prefix.len() && prefix.iter().zip(chain).all(|(a, b)| a.same(b))
}

/// Where following a chain leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Followed {
    /// The fleet's root key at the end of the chain.
    pub root: RootPublic,
    /// Whether that is another key than the one held.
    pub rotated: bool,
}

/// The one rule for taking a chain of successions. A device holding the
/// root key `root` and the chain `held` (empty when it has pinned no
/// recovery key) is offered a roster carrying `offered`:
///
/// 1. `offered` must begin with `held`, statement for statement, each
///    statement being the same words signed by the same recovery key
///    (`SignedSuccession::same`: the root key's randomized signature on
///    the first statement is not part of what is compared). A chain that
///    is shorter is from before a succession this device followed
///    ([`FleetError::Superseded`]); one that differs is another recovery
///    key's ([`FleetError::OtherRecovery`]).
/// 2. Each statement after that is numbered one more than the one before
///    it (the first is 1) and signed by the recovery key the one before
///    it named.
/// 3. The first statement of a chain names its own recovery key, so it
///    must also name the root key this device holds and carry that root
///    key's signature: the only moment the root key has a say.
///
/// Returns the root key the chain ends at; the roster must then verify
/// under it. Nothing here reads a clock, and nothing the root key signs
/// later can shorten, fork or replace a chain.
pub fn follow(
    root: &RootPublic,
    held: &[SignedSuccession],
    offered: &[SignedSuccession],
) -> Result<Followed, FleetError> {
    if offered.len() < held.len() {
        return Err(if begins_with(held, offered) {
            FleetError::Superseded
        } else {
            FleetError::OtherRecovery
        });
    }
    if !begins_with(offered, held) {
        return Err(FleetError::OtherRecovery);
    }
    let mut recovery = match held.last() {
        Some(last) => Some(RecoveryPublic::from_base64(&last.claimed()?.recovery)?),
        None => None,
    };
    let mut current = root.clone();
    for (index, signed) in offered.iter().enumerate().skip(held.len()) {
        let statement = signed.claimed()?;
        if statement.seq != index as u64 + 1 {
            return Err(malformed("a succession is out of order"));
        }
        let named = RootPublic::from_base64(&statement.root)?;
        let next = RecoveryPublic::from_base64(&statement.recovery)?;
        let signature = B64.decode(&signed.signature).map_err(malformed)?;
        let signer = match recovery {
            Some(pinned) => pinned,
            None => {
                // No recovery key pinned: the root key held must say so.
                let by_root = signed
                    .root_signature
                    .as_deref()
                    .and_then(|s| B64.decode(s).ok())
                    .ok_or(FleetError::BadSignature)?;
                if named != current
                    || !current.verify_bytes(SET_CONTEXT, signed.statement.as_bytes(), &by_root)
                {
                    return Err(FleetError::BadSignature);
                }
                next
            }
        };
        if !signer.verify(SUCCESSION_CONTEXT, signed.statement.as_bytes(), &signature) {
            return Err(FleetError::BadSignature);
        }
        current = named;
        recovery = Some(next);
    }
    Ok(Followed {
        rotated: current != *root,
        root: current,
    })
}

/// Checks a whole chain on its own, as a device with no fleet yet takes
/// it with its first roster: every link signed as [`follow`] wants, from a
/// first statement that its own root key signed. Returns the root key it
/// ends at (`None` for an empty chain).
pub fn consistent(chain: &[SignedSuccession]) -> Result<Option<RootPublic>, FleetError> {
    let Some(first) = chain.first() else {
        return Ok(None);
    };
    let origin = RootPublic::from_base64(&first.claimed()?.root)?;
    Ok(Some(follow(&origin, &[], chain)?.root))
}

/// The recovery key a chain ends at.
pub fn pinned(chain: &[SignedSuccession]) -> Option<RecoveryPublic> {
    RecoveryPublic::from_base64(&chain.last()?.claimed().ok()?.recovery).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(n: u8) -> RecoveryCode {
        RecoveryCode::from_secret([n; SECRET_LEN])
    }

    /// A chain's first statement: `code` made the fleet's by `root`.
    fn first(code: &RecoveryCode, root: &RootKey) -> SignedSuccession {
        let key = code.key();
        key.succeed(1, &root.public(), &key.public(), 1_763_456_789)
            .set_by(root)
            .unwrap()
    }

    #[test]
    fn a_code_survives_being_typed_and_a_typo_does_not() {
        let code = code(7);
        let text = code.to_string();
        assert_eq!(text.len(), 39);
        assert_eq!(text.split('-').count(), 8);
        assert_eq!(RecoveryCode::parse(&text), Ok(code.clone()));
        let sloppy = text.to_uppercase().replace('-', " ");
        assert_eq!(RecoveryCode::parse(&sloppy), Ok(code.clone()));
        assert_eq!(code.last_group(), text[35..]);

        // One character changed: caught by the check.
        let mut typo = text.clone().into_bytes();
        typo[0] = if typo[0] == b'0' { b'1' } else { b'0' };
        assert_eq!(
            RecoveryCode::parse(std::str::from_utf8(&typo).unwrap()),
            Err(CodeError::Check)
        );
        assert_eq!(RecoveryCode::parse(&text[..34]), Err(CodeError::Length(28)));
        assert_eq!(
            RecoveryCode::parse(&text.replacen(|c: char| c != '-', "u", 1)),
            Err(CodeError::Character('u'))
        );
        // The same code is the same key; another code is another.
        assert_eq!(code.key().public(), self::code(7).key().public());
        assert_ne!(code.key().public(), self::code(8).key().public());
        assert!(!format!("{code:?}").contains(&text[..4]));
    }

    /// Who may name the fleet's root key, and in what order.
    #[test]
    fn only_the_recovery_key_names_a_new_root_key() {
        let (old, new, thief) = (
            RootKey::generate().unwrap(),
            RootKey::generate().unwrap(),
            RootKey::generate().unwrap(),
        );
        let owner = code(1);
        let set = first(&owner, &old);

        // A device with no recovery key pins the one its root key signed.
        let pinned = follow(&old.public(), &[], std::slice::from_ref(&set)).unwrap();
        assert!(!pinned.rotated);
        // Not one the root key did not sign, or signed for another code.
        let mut unsigned = set.clone();
        unsigned.root_signature = None;
        assert!(matches!(
            follow(&old.public(), &[], &[unsigned]),
            Err(FleetError::BadSignature)
        ));
        let mut swapped = first(&code(2), &old);
        swapped.root_signature = set.root_signature.clone();
        assert!(matches!(
            follow(&old.public(), &[], &[swapped]),
            Err(FleetError::BadSignature)
        ));
        // Nor one that another fleet's root key signed.
        assert!(matches!(
            follow(&old.public(), &[], &[first(&owner, &thief)]),
            Err(FleetError::BadSignature)
        ));

        // The owner replaces the root key with the code.
        let key = owner.key();
        let rotate = key.succeed(2, &new.public(), &key.public(), 0);
        let chain = [set.clone(), rotate.clone()];
        let followed = follow(&old.public(), std::slice::from_ref(&set), &chain).unwrap();
        assert!(followed.rotated);
        assert_eq!(followed.root, new.public());
        // A device that was off since before the code was made follows
        // both steps at once.
        assert_eq!(
            follow(&old.public(), &[], &chain).unwrap().root,
            new.public()
        );
        assert_eq!(consistent(&chain).unwrap(), Some(new.public()));

        // Someone holding the old root key, and not the code, cannot do
        // the same: not with a code of their own in place of the owner's,
        // not by signing the statement with the root key.
        let theirs = code(9).key();
        let forged = theirs.succeed(2, &thief.public(), &theirs.public(), 0);
        assert!(matches!(
            follow(
                &old.public(),
                std::slice::from_ref(&set),
                &[set.clone(), forged.clone()]
            ),
            Err(FleetError::BadSignature)
        ));
        let by_root = forged.set_by(&old).unwrap();
        assert!(matches!(
            follow(
                &old.public(),
                std::slice::from_ref(&set),
                &[set.clone(), by_root]
            ),
            Err(FleetError::BadSignature)
        ));
        // Nor replace the owner's recovery key with a first statement of
        // their own, which the old root key can sign.
        let their_set = first(&code(9), &old);
        assert!(matches!(
            follow(&old.public(), std::slice::from_ref(&set), &[their_set]),
            Err(FleetError::OtherRecovery)
        ));
        // Nor undo it: a device that followed refuses the chain from
        // before, and one with the recovery key dropped.
        assert!(matches!(
            follow(&new.public(), &chain, std::slice::from_ref(&set)),
            Err(FleetError::Superseded)
        ));
        assert!(matches!(
            follow(&new.public(), &chain, &[]),
            Err(FleetError::Superseded)
        ));
        assert!(matches!(
            follow(&old.public(), std::slice::from_ref(&set), &[]),
            Err(FleetError::Superseded)
        ));

        // A statement out of order, or replayed at another place.
        let skipped = key.succeed(3, &new.public(), &key.public(), 0);
        assert!(
            follow(
                &old.public(),
                std::slice::from_ref(&set),
                &[set.clone(), skipped]
            )
            .is_err()
        );
        assert!(follow(&old.public(), &[], std::slice::from_ref(&rotate)).is_err());

        // A new code, made with the old one: the old code signs nothing
        // after it.
        let renewed = code(3).key();
        let renew = key.succeed(3, &new.public(), &renewed.public(), 0);
        let longer = [set.clone(), rotate.clone(), renew];
        assert!(!follow(&new.public(), &chain, &longer).unwrap().rotated);
        let stale = key.succeed(4, &thief.public(), &key.public(), 0);
        let mut after = longer.to_vec();
        after.push(stale);
        assert!(matches!(
            follow(&new.public(), &longer, &after),
            Err(FleetError::BadSignature)
        ));
    }

    /// One statement signed twice is one statement. The root key's
    /// signature over the first statement is randomized, so whoever holds
    /// a root key can make a byte-different copy of the owner's own first
    /// statement; a device that pinned either must follow the owner's
    /// chain all the same, or the thief could leave computers refusing
    /// every roster the recovery code signs afterwards.
    #[test]
    fn a_statement_signed_twice_is_the_same_statement() {
        let root = RootKey::generate().unwrap();
        let owner = code(1);
        let (mine, theirs) = (first(&owner, &root), first(&owner, &root));
        assert_eq!(mine.statement, theirs.statement);
        assert_eq!(mine.signature, theirs.signature);
        assert_ne!(mine.root_signature, theirs.root_signature);
        assert!(mine.same(&theirs));

        // A device that pinned one takes the owner's rotation, whichever
        // copy the roster that brings it carries.
        let key = owner.key();
        let new = RootKey::generate().unwrap();
        let rotate = key.succeed(2, &new.public(), &key.public(), 0);
        for pinned in [&mine, &theirs] {
            let followed = follow(
                &root.public(),
                std::slice::from_ref(pinned),
                &[theirs.clone(), rotate.clone()],
            )
            .unwrap();
            assert!(followed.rotated);
            assert_eq!(followed.root, new.public());
        }

        // A statement of another code is still another chain, and a
        // statement whose recovery signature differs is not taken for one
        // this device verified.
        let other = first(&code(2), &root);
        assert!(!mine.same(&other));
        assert!(matches!(
            follow(&root.public(), std::slice::from_ref(&mine), &[other]),
            Err(FleetError::OtherRecovery)
        ));
        let mut tampered = mine.clone();
        tampered.signature = B64.encode([9u8; 64]);
        assert!(!mine.same(&tampered));
    }

    #[test]
    fn a_recovery_proof_is_for_one_connection_host_and_caller() {
        let key = code(4).key();
        let (host, caller) = (
            Fingerprint::from_bytes([1; 32]),
            Fingerprint::from_bytes([2; 32]),
        );
        let proof = key.proof(&[5; 32], &host, &caller);
        let public = key.public();
        assert!(public.check_proof(&[5; 32], &host, &caller, &proof));
        assert!(!public.check_proof(&[6; 32], &host, &caller, &proof));
        assert!(!public.check_proof(&[5; 32], &caller, &caller, &proof));
        assert!(!public.check_proof(&[5; 32], &host, &host, &proof));
        assert!(
            !code(5)
                .key()
                .public()
                .check_proof(&[5; 32], &host, &caller, &proof)
        );
        // A succession's signature is not a proof, nor the other way.
        let statement = key.succeed(1, &RootKey::generate().unwrap().public(), &public, 0);
        let signature = B64.decode(statement.signature).unwrap();
        assert!(!public.check_proof(&[5; 32], &host, &caller, &signature));
    }
}
