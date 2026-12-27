// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Port of unittest/test_srp.cpp semantics over the Rust srp port: the
// round-trip of the full SRP-6a handshake with fixed private keys, the
// username / username-for-verifier split, non-ASCII passwords, wrong
// password rejection, the A ≡ 0 safety check, and determinism.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_util::srp::{
    create_salted_verification_key, FixedRand, OsSecureRand, SecureRand, SrpError, SrpHashAlgorithm,
    SrpNgType, SrpUser, SrpVerifier,
};

const ALG: SrpHashAlgorithm = SrpHashAlgorithm::Sha256;
const NG: SrpNgType = SrpNgType::Ng2048;

/// Fixed 16-byte salt used everywhere.
const SALT: [u8; 16] = [
    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
];

/// Fixed client private key `a` (32 bytes).
const PRIV_A: [u8; 32] = [0x42; 32];

/// Fixed server private key `b` (32 bytes).
const PRIV_B: [u8; 32] = [0xc3; 32];

/// Runs the full handshake with both private keys and the salt fixed;
/// returns the user's and verifier's `H_AMK`.
fn handshake(
    username: &[u8],
    username_for_verifier: &[u8],
    client_password: &[u8],
    verifier_salt_and_v: Option<(Vec<u8>, Vec<u8>)>,
    server_password: &[u8],
) -> (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>) {
    let (salt, v) = verifier_salt_and_v.unwrap_or_else(|| {
        create_salted_verification_key(
            ALG,
            NG,
            username_for_verifier,
            server_password,
            Some(&SALT),
            &mut OsSecureRand,
        )
        .unwrap()
    });

    let mut user = SrpUser::new(ALG, NG, username, username_for_verifier, client_password);
    let bytes_a = user.start_authentication(Some(&PRIV_A), &mut OsSecureRand).unwrap();

    let mut ver = SrpVerifier::new(
        ALG,
        NG,
        username,
        &salt,
        &v,
        &bytes_a,
        Some(&PRIV_B),
        &mut OsSecureRand,
    )
    .expect("verifier_new failed");

    let bytes_b = ver.bytes_b().to_vec();
    let m_opt = user.process_challenge(&salt, &bytes_b);
    let server_hamk = m_opt
        .as_ref()
        .and_then(|m| ver.verify_session(m).map(|h| h.to_vec()));
    (bytes_b, m_opt, server_hamk)
}

/// test_srp.cpp: srp_test_case — full round-trip with fixed keys.
#[test]
fn test_fixed_privkey_round_trip() {
    let user = b"user";
    let password = b"password";

    let (bytes_b, m, hamk) = handshake(user, user, password, None, password);

    assert!(!bytes_b.is_empty());
    assert_eq!(m.unwrap().len(), 32, "client proof M is 32 bytes");
    assert!(hamk.is_some(), "server did not accept the client proof");
    assert_eq!(hamk.unwrap().len(), 32);
}

/// The username used in the client's M calculation and the username fed to
/// the verifier (x = H(salt || H(username_verifier ":" password))) may
/// differ — upstream test_srp.c exercises the split.
#[test]
fn test_username_split() {
    let username = b"alice";
    let username_for_verifier = b"ALICE";
    let password = b"secret";

    let (_, m, hamk) = handshake(username, username_for_verifier, password, None, password);
    assert!(hamk.is_some(), "split-username handshake must verify");
    assert_eq!(m.unwrap().len(), 32);
}

/// Non-ASCII (multi-byte UTF-8) passwords are passed through as raw bytes.
#[test]
fn test_unicode_password() {
    let user = b"bob";
    let password = "pässwörd🚀123".as_bytes();

    let (_, m, hamk) = handshake(user, user, password, None, password);
    assert!(hamk.is_some(), "unicode-password handshake must verify");
    assert_eq!(m.unwrap().len(), 32);
}

/// Wrong client password: the client produces an M that fails the server
/// proof check (`bytes_HAMK == NULL` upstream).
#[test]
fn test_wrong_password_rejected() {
    let user = b"carol";

    let (salt, v) = create_salted_verification_key(
        ALG, NG, user, b"correct-horse", Some(&SALT), &mut OsSecureRand,
    )
    .unwrap();

    let mut user_obj = SrpUser::new(ALG, NG, user, user, b"battery-staple");
    let bytes_a = user_obj.start_authentication(Some(&PRIV_A), &mut OsSecureRand).unwrap();
    let mut ver = SrpVerifier::new(ALG, NG, user, &salt, &v, &bytes_a, Some(&PRIV_B), &mut FixedRand::new(&[])).unwrap_or_else(|_| panic!());
    let bytes_b = ver.bytes_b().to_vec();
    let m = user_obj.process_challenge(&salt, &bytes_b);
    assert!(m.is_some(), "client side still computes a proof");
    assert!(
        ver.verify_session(&m.unwrap()).is_none(),
        "server must reject the wrong password"
    );
    assert!(!ver.is_authenticated());
}

/// SRP-6a safety check: `srp_verifier_new` fails when A ≡ 0 (mod N)
/// (upstream returns a NULL verifier / NULL bytes_B).
#[test]
fn test_a_zero_safety_check() {
    let user = b"dave";
    let (salt, v) = create_salted_verification_key(
        ALG, NG, user, b"password", Some(&SALT), &mut OsSecureRand,
    )
    .unwrap();

    // A = 0
    let res = SrpVerifier::new(
        ALG, NG, user, &salt, &v, &[0u8], Some(&PRIV_B), &mut FixedRand::new(&[]),
    );
    assert!(matches!(res, Err(SrpError::Err)));

    // A = N (also ≡ 0 mod N). N is 2048-bit, so its byte length is 256.
    let n_bytes = luanti_util::srp::ng_2048_n_bytes();
    let res = SrpVerifier::new(
        ALG, NG, user, &salt, &v, &n_bytes, Some(&PRIV_B), &mut FixedRand::new(&[]),
    );
    assert!(matches!(res, Err(SrpError::Err)));
}

/// Same inputs (salt, private keys, password) produce byte-identical
/// protocol values: A, B, M and H_AMK.
#[test]
fn test_determinism() {
    let user = b"erin";
    let password = b"hunter2";

    let (salt, v) = create_salted_verification_key(
        ALG, NG, user, password, Some(&SALT), &mut OsSecureRand,
    )
    .unwrap();
    let (salt2, v2) = create_salted_verification_key(
        ALG, NG, user, password, Some(&SALT), &mut OsSecureRand,
    )
    .unwrap();
    assert_eq!(salt, salt2, "salt must be passed through unchanged");
    assert_eq!(v, v2, "verifier generation must be deterministic for a fixed salt");

    let mut u1 = SrpUser::new(ALG, NG, user, user, password);
    let a1 = u1.start_authentication(Some(&PRIV_A), &mut FixedRand::new(&[])).unwrap();
    let mut u2 = SrpUser::new(ALG, NG, user, user, password);
    let a2 = u2.start_authentication(Some(&PRIV_A), &mut FixedRand::new(&[])).unwrap();
    assert_eq!(a1, a2, "A must be deterministic for a fixed private key");

    let mut ver1 =
        SrpVerifier::new(ALG, NG, user, &salt, &v, &a1, Some(&PRIV_B), &mut FixedRand::new(&[])).unwrap();
    let mut ver2 =
        SrpVerifier::new(ALG, NG, user, &salt, &v, &a2, Some(&PRIV_B), &mut FixedRand::new(&[])).unwrap();
    assert_eq!(ver1.bytes_b(), ver2.bytes_b(), "B must be deterministic for fixed b");
    assert_eq!(ver1.session_key(), ver2.session_key());

    let m1: Option<Vec<u8>> = u1.process_challenge(&salt, ver1.bytes_b());
    let m2: Option<Vec<u8>> = u2.process_challenge(&salt, ver2.bytes_b());
    assert_eq!(m1, m2, "M must be deterministic");
    let h1 = ver1.verify_session(&m1.unwrap()).unwrap().to_vec();
    let h2 = ver2.verify_session(&m2.unwrap()).unwrap().to_vec();
    assert_eq!(h1, h2, "H_AMK must be deterministic");
    assert!(u1.verify_session(&h1));
    assert!(u2.verify_session(&h2));
}

/// The OS RNG hook is wired through the trait (smoke test; only checks the
/// fill semantics, not entropy).
#[test]
fn test_secure_rand_hook() {
    let mut a = [0u8; 16];
    assert!(OsSecureRand.fill_buf(&mut a));
    let mut f = FixedRand::new(&[1, 2, 3, 4]);
    let mut b = [0u8; 4];
    assert!(f.fill_buf(&mut b));
    assert_eq!(b, [1, 2, 3, 4]);
    assert!(!f.fill_buf(&mut b), "exhausted fixed source fails like SRP_ERR");
}

/// Bit-exactness check against the upstream C implementation: the same
/// inputs (user "user", password "password", the fixed salt and private
/// keys above) run through `src/util/srp.cpp` (compiled against mini-gmp)
/// produce exactly these values.
#[test]
fn test_bit_exact_against_upstream_c() {
    let user = b"user";
    let password = b"password";

    let (salt, v) = create_salted_verification_key(
        ALG, NG, user, password, Some(&SALT), &mut OsSecureRand,
    )
    .unwrap();
    let expect_v = hex(
        "9B782B08641C5D1619E264E29206007B8FF23A8A53856704037F92C4FAC93A9313\
AC997134FD8251F57FCBC51B9E25D6BDE92BFC4E2EA26B37473982395C8F9FCEB2C91D70C91032D73A1B27EA5A40CD2AF37408E07B4CCC87484A0708E538D81C8CF9B3AFA03014B1F46E7AA48C28865B14080A710CA5017438BFADA180B2B400F482F0D23B7766B6D063BB354E59CAB29C0D333B8095CA9D68106447C6862455D5D2CE576B9A85426FC02CDE24CA2C274806F28FAB8F211AA140B4B7B02F97693908AF601D03CB97534B15303225C91D4BFC8700FA75EB9A5420CAF024B76D9E1838D44F9C2EEDE13EDF67A11CA549BC20233AA70E0E340705F8D33B864878",
    );
    assert_eq!(salt, SALT.to_vec());
    assert_eq!(v, expect_v, "verifier v must match the C implementation");

    let mut user_obj = SrpUser::new(ALG, NG, user, user, password);
    let bytes_a = user_obj.start_authentication(Some(&PRIV_A), &mut FixedRand::new(&[])).unwrap();
    let expect_a = hex(
        "8701FE90082CFD99B2141D58958AB737FD3049DE28D934FFF0A813E3D222AA1000E698E30A8623C4AF3541BF1A8312A8B101527AF8A1EF4476CAF434CECCB23D46143D543036BC14086CFEA5EC81E5880B536F1FB7B7DFCB31478AB838175FA2806CC492B1E038F004D8E5F178421628812AA1BFB8B8E56B14155763E11D7A8C8EC4AD94BF64ED669C1F94B6FC53FB22DD61ABE6B1F911F1406E59379BC0BAF888C4F42B1870B4920A2479353BA76BEA7222B628676F83F5C23D9CCFFB8EFCFD97C7E1C8AE6BEFE4916DA237359A1EFA79D57387C0B0303D65AA6762EAE60A1F5894457A3A3BA10D522AC01490E0D8EF0AA7949D91B500726499C941E9791F6A",
    );
    assert_eq!(bytes_a, expect_a, "A must match the C implementation");

    let mut ver = SrpVerifier::new(
        ALG, NG, user, &salt, &v, &bytes_a, Some(&PRIV_B), &mut FixedRand::new(&[]),
    )
    .expect("verifier_new failed");
    let expect_b = hex(
        "A940A057F18C0FE1251E4D2263C942F15BE0871D7E03D8B31927447AB1F0952607B656D79BD3CCB2314776BB7C471C0B8B9A06378752E5E478FDD3730345463B73FCB091DD5997CA5CA531000F5F31DE041A3D74EF8FDEA8907EC80F5BA229F77BCC09C57714A8D2F43701CE725682666D8086431C4EE78C732285522CAB59D3D2D5D35D14060B6A49C4B9DB3AD30C2BBC1332896D07775AC08DE64CA06C79BA4C1ADA0849F4F37D1262C45BDE496DAC4B300AAA4BD0246AAB50598E4E4C5A0756C2DAE321D7F4ABF7861525358CDC1C70AF015933BD2E1099577FBF41D582574DDD60E6FF561161F68A0EA02047D8F386E0EFABAE76F2160CC61462A03BB55D",
    );
    assert_eq!(ver.bytes_b(), expect_b, "B must match the C implementation");

    let m = user_obj.process_challenge(&salt, ver.bytes_b()).unwrap();
    let expect_m =
        hex("95D7A4AE157F531CF1A7E2B05FC31CBFCF0B5A6B6A26D80A3FB81D3191C582A3");
    assert_eq!(m, expect_m, "M must match the C implementation");

    let hamk = ver.verify_session(&m).unwrap().to_vec();
    let expect_hamk =
        hex("5F648FB00E98CCF2215B4B0E48CBDED443DCA75A1682D91A81E494EB34967996");
    assert_eq!(hamk, expect_hamk, "H_AMK must match the C implementation");
}

fn hex(s: &str) -> Vec<u8> {
    let d: Vec<u8> = s
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_digit(16).unwrap() as u8)
        .collect();
    d.chunks(2)
        .map(|c| (c[0] << 4) | c[1])
        .collect()
}
