// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2015, 2016 est31 <MTest31@outlook.com>
//
// 1:1 port of `src/util/auth.cpp` (the SRP verifier helpers used by the
// network layer). `translate_password` hashes the client-entered password
// for the legacy mechanism; the srp_* helpers wrap
// [`luanti_util::srp::create_salted_verification_key`] and base64-encode the
// result into the DB-ready `#1#<salt>#<verifier>` format.

use luanti_util::base64::{base64_decode, base64_encode, base64_is_valid};
use luanti_util::hashing::sha1;
use luanti_util::srp::{
    create_salted_verification_key, SrpHashAlgorithm, SrpNgType, SecureRand,
};
use luanti_util::string::{lowercase, str_split};

/// SRP parameters used everywhere in the auth layer (upstream hardcodes
/// these in `gen_srp_v`).
const SRP_ALG: SrpHashAlgorithm = SrpHashAlgorithm::Sha256;
const SRP_NG: SrpNgType = SrpNgType::Ng2048;

/// `translate_password`: an sha-1 hash of the player's name combined with
/// the password entered, base64-encoded. That's what the server uses as
/// their password. (Exception: if the password field is blank, a blank
/// password is sent — backwards compatibility with password-less players.)
pub fn translate_password(name: &str, password: &str) -> String {
    if password.is_empty() {
        return String::new();
    }
    let slt = format!("{name}{password}");
    let digest = sha1(slt.as_bytes());
    base64_encode(digest.as_bytes())
}

/// `gen_srp_v` + `generate_srp_verifier`: creates a verification key with
/// the given salt.
pub fn generate_srp_verifier(name: &str, password: &str, salt: &[u8]) -> Vec<u8> {
    let n_name = lowercase(name);
    let (_, bytes_v) = create_salted_verification_key(
        SRP_ALG,
        SRP_NG,
        n_name.as_bytes(),
        password.as_bytes(),
        Some(salt),
        &mut PassthroughRand,
    )
    .unwrap_or_else(|_| panic!("Couldn't create salted SRP verifier"));
    bytes_v
}

/// `generate_srp_verifier_and_salt`: creates a verification key and a fresh
/// random salt (drawn from `rng`, i.e. the `secure_rand_fill_buf` hook).
pub fn generate_srp_verifier_and_salt(
    name: &str,
    password: &str,
    rng: &mut dyn SecureRand,
) -> (Vec<u8>, Vec<u8>) {
    let mut salt = [0u8; 16];
    let ok = rng.fill_buf(&mut salt);
    if !ok {
        panic!("Couldn't create salted SRP verifier");
    }
    let n_name = lowercase(name);
    let (salt, bytes_v) = create_salted_verification_key(
        SRP_ALG,
        SRP_NG,
        n_name.as_bytes(),
        password.as_bytes(),
        Some(&salt),
        rng,
    )
    .unwrap_or_else(|_| panic!("Couldn't create salted SRP verifier"));
    (bytes_v, salt)
}

/// `get_encoded_srp_verifier`: generates a salted verifier and encodes it
/// as the DB-ready string.
pub fn get_encoded_srp_verifier(
    name: &str,
    password: &str,
    rng: &mut dyn SecureRand,
) -> String {
    let (verifier, salt) = generate_srp_verifier_and_salt(name, password, rng);
    encode_srp_verifier(&verifier, &salt)
}

/// `encode_srp_verifier`: `#1#<base64 salt>#<base64 verifier>`.
pub fn encode_srp_verifier(verifier: &[u8], salt: &[u8]) -> String {
    format!("#1#{}#{}", base64_encode(salt), base64_encode(verifier))
}

/// `decode_srp_verifier_and_salt`: reads the DB-formatted SRP verifier and
/// returns `(verifier, salt)`.
pub fn decode_srp_verifier_and_salt(encoded: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let components = str_split(encoded, '#');

    if components.len() != 4
        || components[1] != "1" // 1 means srp
        || !base64_is_valid(&components[2])
        || !base64_is_valid(&components[3])
    {
        return None;
    }

    let salt = base64_decode(&components[2]);
    let verifier = base64_decode(&components[3]);
    Some((verifier, salt))
}

/// RNG adapter for `generate_srp_verifier`: the salt is caller-provided, so
/// the internal hook is never used (`create_salted_verification_key` only
/// draws randomness when the salt is `None`).
struct PassthroughRand;

impl SecureRand for PassthroughRand {
    fn fill_buf(&mut self, _buf: &mut [u8]) -> bool {
        false
    }
}
