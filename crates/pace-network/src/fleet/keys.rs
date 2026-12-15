//! The fleet's root key and what it signs: the roster's envelope, and the
//! statement that a key was removed.

use super::*;

/// Prefixed to the roster's bytes before signing, so a roster signature
/// can never be mistaken for a signature over anything else.
const SIGNING_CONTEXT: &[u8] = b"paceremote roster v1\0";

/// Prefixed to a removal statement's bytes before signing
/// ([`RemovalStatement`]), so it can pass for nothing else the root key
/// signs.
const REMOVAL_CONTEXT: &[u8] = b"paceremote removal v1\0";

/// The fleet's root public key: an uncompressed P-256 point.
#[derive(Clone, PartialEq, Eq)]
pub struct RootPublic(pub(super) Vec<u8>);

impl RootPublic {
    /// Reads a public key from its base64, as a roster carries it.
    pub fn from_base64(text: &str) -> Result<Self, FleetError> {
        let bytes = B64.decode(text.trim()).map_err(malformed)?;
        if bytes.len() != 65 || bytes[0] != 4 {
            return Err(malformed("the root public key isn't a P-256 point"));
        }
        Ok(Self(bytes))
    }

    /// The key's base64, as a roster carries it.
    pub fn to_base64(&self) -> String {
        B64.encode(&self.0)
    }

    /// Checks a signature this key made over `context` and `body`, as
    /// [`RootKey::sign_bytes`] makes it. For documents other than the
    /// roster (grants), each with a context of its own.
    pub(crate) fn verify_bytes(&self, context: &[u8], body: &[u8], signature: &[u8]) -> bool {
        let mut message = context.to_vec();
        message.extend_from_slice(body);
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &self.0)
            .verify(&message, signature)
            .is_ok()
    }

    /// The fleet's ID: the first 8 bytes of the key's SHA-256, in hex. For
    /// people and logs; trust always uses the whole key.
    pub fn fleet_id(&self) -> String {
        hex::encode(&Sha256::digest(&self.0)[..8])
    }

    /// Checks a signed roster against this key and returns what it says:
    /// signed by this key, naming it as its root, and naming every member
    /// as a member can be named ([`valid_name`]).
    pub fn verify(&self, signed: &str) -> Result<Roster, FleetError> {
        let envelope: Envelope = serde_json::from_str(signed).map_err(malformed)?;
        let signature = B64.decode(&envelope.signature).map_err(malformed)?;
        let mut message = SIGNING_CONTEXT.to_vec();
        message.extend_from_slice(envelope.roster.as_bytes());
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &self.0)
            .verify(&message, &signature)
            .map_err(|_| FleetError::BadSignature)?;
        let roster: Roster = serde_json::from_str(&envelope.roster).map_err(malformed)?;
        // The roster names its own root; it must be this one, or a roster
        // of another fleet signed by a key that happens to be ours could
        // pass for this fleet's.
        if roster.root != self.to_base64() {
            return Err(FleetError::OtherFleet(roster.fleet.clone()));
        }
        // A member's name goes on from here into what is typed, shown and
        // written for other programs to read (this device's SSH settings,
        // one block per computer). No admin device signs a name outside
        // what a name can be ([`Roster::enroll`]), so a roster that has
        // one is refused whole, like any other that is not well formed:
        // taking the rest of it would have this device act on a list that
        // differs from the one it holds and passes on.
        if roster.members.iter().any(|m| !valid_name(&m.name)) {
            return Err(malformed(
                "it names a device outside what a name can be (1 to 32 letters, digits, '.', \
                 '-' or '_')",
            ));
        }
        // What a person reads as a device's name is drawn in every app:
        // held to what a label can be, as the name is.
        if roster
            .members
            .iter()
            .any(|m| m.label.as_deref().is_some_and(|l| !valid_label(l)))
        {
            return Err(malformed(
                "it shows a device's name with characters a name can't show",
            ));
        }
        Ok(roster)
    }
}

impl fmt::Debug for RootPublic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RootPublic({})", self.fleet_id())
    }
}

/// The fleet's root signing key. Only admins hold it.
pub struct RootKey {
    pkcs8: Vec<u8>,
    pair: EcdsaKeyPair,
}

impl RootKey {
    /// A new root key.
    pub fn generate() -> Result<Self, FleetError> {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|_| malformed("can't generate a key"))?;
        Self::from_pkcs8(pkcs8.as_ref())
    }

    /// The root key in its PKCS#8 DER.
    pub fn from_pkcs8(der: &[u8]) -> Result<Self, FleetError> {
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der, &SystemRandom::new())
                .map_err(|_| malformed("the fleet key isn't a P-256 PKCS#8 key"))?;
        Ok(Self {
            pkcs8: der.to_vec(),
            pair,
        })
    }

    /// Its PKCS#8 DER, to keep or to hand over.
    pub fn pkcs8(&self) -> &[u8] {
        &self.pkcs8
    }

    /// Its public half.
    pub fn public(&self) -> RootPublic {
        RootPublic(self.pair.public_key().as_ref().to_vec())
    }

    /// Signs `context` followed by `body`. The context keeps a signature
    /// over one kind of document from passing for another.
    pub(crate) fn sign_bytes(&self, context: &[u8], body: &[u8]) -> Result<Vec<u8>, FleetError> {
        let mut message = context.to_vec();
        message.extend_from_slice(body);
        Ok(self
            .pair
            .sign(&SystemRandom::new(), &message)
            .map_err(|_| malformed("signing failed"))?
            .as_ref()
            .to_vec())
    }

    /// Signs `roster`, returning the document to store and send. The
    /// roster's `root` and `fleet` are set from this key.
    pub fn sign(&self, roster: &Roster) -> Result<String, FleetError> {
        let mut roster = roster.clone();
        roster.root = self.public().to_base64();
        roster.fleet = self.public().fleet_id();
        // Each key removed since the last signing gets a statement, which
        // hosts hand to that key alone (`exchange::refusal`): one for the
        // keys of each member taken out together (a machine's host and
        // viewing keys), one each for the rest.
        let mut stated: Vec<Fingerprint> = roster
            .removals
            .iter()
            .filter_map(|s| s.claimed().ok())
            .flat_map(|s| s.keys)
            .collect();
        let groups = std::mem::take(&mut roster.removing);
        let singles = roster.removed.iter().map(|k| (vec![*k], false));
        let groups: Vec<(Vec<Fingerprint>, bool)> = groups.into_iter().chain(singles).collect();
        for (keys, replaced) in groups {
            let keys: Vec<Fingerprint> = keys
                .into_iter()
                .filter(|k| roster.is_removed(k) && !stated.contains(k))
                .collect();
            if keys.is_empty() {
                continue;
            }
            stated.extend(&keys);
            let statement = RemovalStatement {
                fleet: roster.fleet.clone(),
                keys,
                version: roster.version,
                replaced,
                clock: roster.clock.clone(),
            };
            roster.removals.push(self.sign_removal(&statement)?);
        }
        let body = serde_json::to_string_pretty(&roster).map_err(malformed)?;
        let mut message = SIGNING_CONTEXT.to_vec();
        message.extend_from_slice(body.as_bytes());
        let signature = self
            .pair
            .sign(&SystemRandom::new(), &message)
            .map_err(|_| malformed("signing failed"))?;
        serde_json::to_string_pretty(&Envelope {
            roster: body,
            signature: B64.encode(signature.as_ref()),
        })
        .map_err(malformed)
    }

    /// Signs a statement that one key was removed.
    pub fn sign_removal(&self, statement: &RemovalStatement) -> Result<SignedRemoval, FleetError> {
        let body = serde_json::to_string(statement).map_err(malformed)?;
        let signature = self.sign_bytes(REMOVAL_CONTEXT, body.as_bytes())?;
        Ok(SignedRemoval {
            statement: body,
            signature: B64.encode(signature),
            succession: Vec::new(),
        })
    }
}

/// A signed roster as stored and sent: the roster's JSON text exactly as
/// signed, and the signature over it. Keeping the text means checking it
/// never depends on how JSON is re-serialized.
#[derive(Serialize, Deserialize)]
pub(super) struct Envelope {
    pub(super) roster: String,
    pub(super) signature: String,
}

/// Reads the root public key a signed roster names, without trusting it.
/// Only for a device with no fleet yet, which must then decide on other
/// grounds whether to accept it.
pub fn claimed_root(signed: &str) -> Result<RootPublic, FleetError> {
    RootPublic::from_base64(&claimed_roster(signed)?.root)
}

/// What a signed roster says, unchecked: for reading the chain of
/// successions it carries before deciding which key must have signed it.
pub(crate) fn claimed_roster(signed: &str) -> Result<Roster, FleetError> {
    let envelope: Envelope = serde_json::from_str(signed).map_err(malformed)?;
    serde_json::from_str(&envelope.roster).map_err(malformed)
}

/// The root key's word that one key was removed from the fleet: all a
/// host gives a caller holding that key, so a removed machine learns of
/// its removal, with proof it can check against the root key it holds,
/// and nothing else about the fleet: not its members, their keys or
/// addresses, nor anything that changes after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalStatement {
    /// The fleet's ID.
    pub fleet: String,
    /// The keys removed: those one member held, taken out together.
    pub keys: Vec<Fingerprint>,
    /// The roster version it was removed in (for a key removed by a
    /// version that made no statements, the first version that did).
    pub version: u64,
    /// Another machine took its member's name: it was replaced, not
    /// only removed.
    #[serde(default)]
    pub replaced: bool,
    /// What the roster that removed it had seen (`merge`), so a device
    /// holding a roster signed apart from that one still believes it.
    #[serde(default, skip_serializing_if = "Clock::is_empty")]
    pub clock: Clock,
}

/// A [`RemovalStatement`] as signed: its JSON text exactly as signed, and
/// the root key's signature over it. Kept in the roster, and sent alone
/// (`Control::Removed`) to the key it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRemoval {
    pub statement: String,
    pub signature: String,
    /// Only on a statement sent to a machine that holds the fleet under a
    /// root key since replaced (a fleet taken over with its recovery code
    /// left it out): the fleet's chain of successions, through which that
    /// machine gets from the root key it holds to the one that signed
    /// ([`Fleet::removal_checked`]). Never in a roster, whose own chain
    /// stands beside its statements, and outside what was signed: the
    /// chain is checked link by link on its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub succession: Vec<SignedSuccession>,
}

impl SignedRemoval {
    /// What it says, unchecked: for finding the statement for a key.
    pub fn claimed(&self) -> Result<RemovalStatement, FleetError> {
        serde_json::from_str(&self.statement).map_err(malformed)
    }

    /// The text that travels: this, as JSON.
    pub fn to_text(&self) -> String {
        serde_json::to_string(self).expect("a statement serializes")
    }

    /// Reads a signed statement from its text.
    pub fn from_text(text: &str) -> Result<Self, FleetError> {
        serde_json::from_str(text).map_err(malformed)
    }

    /// What it says, if `root` signed it.
    pub fn verify(&self, root: &RootPublic) -> Result<RemovalStatement, FleetError> {
        let signature = B64.decode(&self.signature).map_err(malformed)?;
        if !root.verify_bytes(REMOVAL_CONTEXT, self.statement.as_bytes(), &signature) {
            return Err(FleetError::BadSignature);
        }
        let statement = self.claimed()?;
        if statement.fleet != root.fleet_id() {
            return Err(FleetError::OtherFleet(statement.fleet));
        }
        Ok(statement)
    }
}

/// The key a statement claims to remove, or a key nothing has when it
/// cannot be read (which [`Fleet::removal_statement`] then refuses).
pub(super) fn statement_key(signed: &SignedRemoval) -> Fingerprint {
    signed
        .claimed()
        .ok()
        .and_then(|s| s.keys.first().copied())
        .unwrap_or(Fingerprint::from_bytes([0; 32]))
}
