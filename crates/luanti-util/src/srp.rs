// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010, 2013 Tom Cocagne, 2015 est31 <MTest31@outlook.com>
//
// 1:1 port of `src/util/srp.cpp` + `srp.h` (the csrp-gmp SRP-6a
// implementation) over `num-bigint` instead of GMP. Only the SHA-256 hash
// algorithm is enabled, matching upstream (`CSRP_USE_SHA256`; the SHA-1 /
// SHA-224 / SHA-384 / SHA-512 cases are commented out upstream too).
//
// The `porting::secure_rand_fill_buf` hook of upstream is represented by the
// [`SecureRand`] trait; implementations inject the randomness source, so
// tests can supply fixed bytes for full determinism.
//
// All arithmetic is bit-exact with the C code: numbers serialize as minimal
// big-endian byte strings (`mpz_export`), hashes feed minimal byte
// representations, `mpz_mod` is the non-negative (floored) remainder — the
// `subm` helper implements `((a % d) + d - (b % d)) % d` for that.

use num_bigint::BigUint;
use num_traits::Num;
use num_traits::Zero;

use crate::hashing::sha256::sha256;

/// `CSRP_MAX_HASH` / `SHA256_DIGEST_LENGTH`.
pub const SRP_MAX_HASH: usize = 32;

/// `SRP_HashAlgorithm`: only SHA-256 is compiled in upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SrpHashAlgorithm {
    Sha256,
}

/// `SRP_NGType`. The constants are Appendix A of RFC 5054, verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SrpNgType {
    Ng1024,
    Ng2048,
    Ng4096,
    Ng8192,
    /// `SRP_NG_CUSTOM` — ASCII hex of N and g.
    Custom(&'static str, &'static str),
}

/* global_Ng_constants[] (util/srp.cpp), pulled from RFC 5054 Appendix A */

const NG_1024_N: &str = "EEAF0AB9ADB38DD69C33F80AFA8FC5E86072618775FF3C0B9EA2314C\
9C256576D674DF7496EA81D3383B4813D692C6E0E0D5D8E250B98BE4\
8E495C1D6089DAD15DC7D7B46154D6B6CE8EF4AD69B15D4982559B29\
7BCF1885C529F566660E57EC68EDBC3C05726CC02FD4CBF4976EAA9A\
FD5138FE8376435B9FC61D2FC0EB06E3";

const NG_2048_N: &str = "AC6BDB41324A9A9BF166DE5E1389582FAF72B6651987EE07FC319294\
3DB56050A37329CBB4A099ED8193E0757767A13DD52312AB4B03310D\
CD7F48A9DA04FD50E8083969EDB767B0CF6095179A163AB3661A05FB\
D5FAAAE82918A9962F0B93B855F97993EC975EEAA80D740ADBF4FF74\
7359D041D5C33EA71D281E446B14773BCA97B43A23FB801676BD207A\
436C6481F1D2B9078717461A5B9D32E688F87748544523B524B0D57D\
5EA77A2775D2ECFA032CFBDBF52FB3786160279004E57AE6AF874E73\
03CE53299CCC041C7BC308D82A5698F3A8D0C38271AE35F8E9DBFBB6\
94B5C803D89F7AE435DE236D525F54759B65E372FCD68EF20FA7111F\
9E4AFF73";

const NG_4096_N: &str = "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E08\
8A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B\
302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9\
A637ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5AE9F24117C4B1FE6\
49286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8\
FD24CF5F83655D23DCA3AD961C62F356208552BB9ED529077096966D\
670C354E4ABC9804F1746C08CA18217C32905E462E36CE3BE39E772C\
180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF695581718\
3995497CEA956AE515D2261898FA051015728E5A8AAAC42DAD33170D\
04507A33A85521ABDF1CBA64ECFB850458DBEF0A8AEA71575D060C7D\
B3970F85A6E1E4C7ABF5AE8CDB0933D71E8C94E04A25619DCEE3D226\
1AD2EE6BF12FFA06D98A0864D87602733EC86A64521F2B18177B200C\
BBE117577A615D6C770988C0BAD946E208E24FA074E5AB3143DB5BFC\
E0FD108E4B82D120A92108011A723C12A787E6D788719A10BDBA5B26\
99C327186AF4E23C1A946834B6150BDA2583E9CA2AD44CE8DBBBC2DB\
04DE8EF92E8EFC141FBECAA6287C59474E6BC05D99B2964FA090C3A2\
233BA186515BE7ED1F612970CEE2D7AFB81BDD762170481CD0069127\
D5B05AA993B4EA988D8FDDC186FFB7DC90A6C08F4DF435C934063199\
FFFFFFFFFFFFFFFF";

const NG_4096_G: &str = "5";

const NG_8192_N: &str = "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E08\
8A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B\
302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9\
A637ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5AE9F24117C4B1FE6\
49286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8\
FD24CF5F83655D23DCA3AD961C62F356208552BB9ED529077096966D\
670C354E4ABC9804F1746C08CA18217C32905E462E36CE3BE39E772C\
180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF695581718\
3995497CEA956AE515D2261898FA051015728E5A8AAAC42DAD33170D\
04507A33A85521ABDF1CBA64ECFB850458DBEF0A8AEA71575D060C7D\
B3970F85A6E1E4C7ABF5AE8CDB0933D71E8C94E04A25619DCEE3D226\
1AD2EE6BF12FFA06D98A0864D87602733EC86A64521F2B18177B200C\
BBE117577A615D6C770988C0BAD946E208E24FA074E5AB3143DB5BFC\
E0FD108E4B82D120A92108011A723C12A787E6D788719A10BDBA5B26\
99C327186AF4E23C1A946834B6150BDA2583E9CA2AD44CE8DBBBC2DB\
04DE8EF92E8EFC141FBECAA6287C59474E6BC05D99B2964FA090C3A2\
233BA186515BE7ED1F612970CEE2D7AFB81BDD762170481CD0069127\
D5B05AA993B4EA988D8FDDC186FFB7DC90A6C08F4DF435C934028492\
36C3FAB4D27C7026C1D4DCB2602646DEC9751E763DBA37BDF8FF9406\
AD9E530EE5DB382F413001AEB06A53ED9027D831179727B0865A8918\
DA3EDBEBCF9B14ED44CE6CBACED4BB1BDB7F1447E6CC254B33205151\
2BD7AF426FB8F401378CD2BF5983CA01C64B92ECF032EA15D1721D03\
F482D7CE6E74FEF6D55E702F46980C82B5A84031900B1C9E59E7C97F\
BEC7E8F323A97A7E36CC88BE0F1D45B7FF585AC54BD407B22B4154AA\
CC8F6D7EBF48E1D814CC5ED20F8037E0A79715EEF29BE32806A1D58B\
B7C5DA76F550AA3D8A1FBFF0EB19CCB1A313D55CDA56C9EC2EF29632\
387FE8D76E3C0468043E8F663F4860EE12BF2D5B0B7474D6E694F91E\
6DBE115974A3926F12FEE5E438777CB6A932DF8CD8BEC4D073B931BA\
3BC832B68D9DD300741FA7BF8AFC47ED2576F6936BA424663AAB639C\
5AE4F5683423B4742BF1C978238F16CBE39D652DE3FDB8BEFC848AD9\
22222E04A4037C0713EB57A81A23F0C73473FC646CEA306B4BCBC886\
2F8385DDFA9D4B7FA2C087E879683303ED5BDD3A062B3CF5B3A278A6\
6D2A13F83F44F82DDF310EE074AB6A364597E899A0255DC164F31CC5\
0846851DF9AB48195DED7EA1B1D510BD7EE74D73FAF36BC31ECFA268\
359046F4EB879F924009438B481C6CD7889A002ED5EE382BC9190DA6\
FC026E479558E4475677E9AA9E3050E2765694DFC81F56E880B96E71\
60C980DD98EDD3DFFFFFFFFFFFFFFFFF";

const NG_8192_G: &str = "13";

/// `new_ng(ng_type, n_hex, g_hex)`: resolves the (N, g) pair.
fn ng_pair(ng_type: SrpNgType) -> (BigUint, BigUint) {
    let (n_hex, g_hex) = match ng_type {
        SrpNgType::Ng1024 => (NG_1024_N, "2"),
        SrpNgType::Ng2048 => (NG_2048_N, "2"),
        SrpNgType::Ng4096 => (NG_4096_N, NG_4096_G),
        SrpNgType::Ng8192 => (NG_8192_N, NG_8192_G),
        SrpNgType::Custom(n_hex, g_hex) => (n_hex, g_hex),
    };
    // mpz_set_str(…, 16)
    (
        parse_hex(n_hex),
        parse_hex(g_hex),
    )
}

/// ASCII hex (uppercase, possibly with line-continuation whitespace) -> BigUint.
fn parse_hex(s: &str) -> BigUint {
    let digits: String = s
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect();
    BigUint::from_str_radix(&digits, 16).unwrap_or(BigUint::zero())
}

/* porting::secure_rand_fill_buf hook */

/// Replacement for the `porting::secure_rand_fill_buf` hook: fills `buf`
/// with cryptographically secure random bytes. Returning `false` mirrors
/// upstream's failure signal (`SRP_ERR`).
pub trait SecureRand {
    fn fill_buf(&mut self, buf: &mut [u8]) -> bool;
}

/// OS implementation of [`SecureRand`] (reads `/dev/urandom`, like upstream's
/// `porting` code does on Linux).
pub struct OsSecureRand;

impl SecureRand for OsSecureRand {
    fn fill_buf(&mut self, buf: &mut [u8]) -> bool {
        use std::io::Read;
        match std::fs::File::open("/dev/urandom") {
            Ok(mut f) => f.read_exact(buf).is_ok(),
            Err(_) => false,
        }
    }
}

/// Injectable bytes for tests / deterministic callers.
pub struct FixedRand {
    bytes: Vec<u8>,
    pos: usize,
}

impl FixedRand {
    pub fn new(bytes: &[u8]) -> Self {
        FixedRand { bytes: bytes.to_vec(), pos: 0 }
    }
}

impl SecureRand for FixedRand {
    fn fill_buf(&mut self, buf: &mut [u8]) -> bool {
        if self.pos + buf.len() > self.bytes.len() {
            return false;
        }
        buf.copy_from_slice(&self.bytes[self.pos..self.pos + buf.len()]);
        self.pos += buf.len();
        true
    }
}

/* mpz helpers */

/// `mpz_num_bytes`: minimal byte length of the big-endian representation.
fn mpz_num_bytes(op: &BigUint) -> usize {
    op.bits().div_ceil(8) as usize
}

/// `mpz_to_bin`: minimal big-endian bytes (empty for zero, like `mpz_export`).
fn mpz_to_bin(op: &BigUint) -> Vec<u8> {
    let mut bytes = op.to_bytes_be();
    if bytes.len() == 1 && bytes[0] == 0 {
        bytes.clear(); // mpz_export produces 0 bytes for 0
    }
    bytes
}

/// `mpz_from_bin`.
fn mpz_from_bin(s: &[u8]) -> BigUint {
    BigUint::from_bytes_be(s)
}

/// `mpz_mulm`: (op1 * op2) mod d.
fn mpz_mulm(op1: &BigUint, op2: &BigUint, d: &BigUint) -> BigUint {
    (op1 * op2) % d
}

/// `mpz_addm`: (op1 + op2) mod d.
fn mpz_addm(op1: &BigUint, op2: &BigUint, d: &BigUint) -> BigUint {
    (op1 + op2) % d
}

/// `mpz_subm`: (op1 - op2) mod d, with the non-negative remainder
/// `((a % d) + d - (b % d)) % d` (mpz_mod semantics).
fn mpz_subm(op1: &BigUint, op2: &BigUint, d: &BigUint) -> BigUint {
    let a = op1 % d;
    let b = op2 % d;
    (&a + d - &b) % d
}

/* hash plumbing (hash_init/hash_update/hash_final/hash collapsed to
   SHA-256; the other algorithms are commented out upstream) */

fn hash(d: &[u8]) -> [u8; SRP_MAX_HASH] {
    sha256(d)
}

fn hash_len(alg: SrpHashAlgorithm) -> usize {
    let _ = alg; // only SHA-256 is compiled in (upstream CSRP_USE_SHA256)
    SRP_MAX_HASH
}

/// `H_nn`: hash of the two numbers, each zero-padded to `len_N` bytes, laid
/// out back to back in a `2 * len_N` buffer.
fn h_nn(alg: SrpHashAlgorithm, n: &BigUint, n1: &BigUint, n2: &BigUint) -> Option<BigUint> {
    let len_n = mpz_num_bytes(n);
    let bin1 = mpz_to_bin(n1);
    let bin2 = mpz_to_bin(n2);
    if bin1.len() > len_n || bin2.len() > len_n {
        return None;
    }
    let mut bin = vec![0u8; 2 * len_n];
    bin[(len_n - bin1.len())..len_n].copy_from_slice(&bin1);
    bin[(2 * len_n - bin2.len())..].copy_from_slice(&bin2);
    let buff = hash(&bin);
    Some(mpz_from_bin(&buff[..hash_len(alg)]))
}

/// `H_ns`: hash of `n || bytes`.
fn h_ns(alg: SrpHashAlgorithm, n: &[u8], bytes: &[u8]) -> BigUint {
    let mut bin = Vec::with_capacity(n.len() + bytes.len());
    bin.extend_from_slice(n);
    bin.extend_from_slice(bytes);
    let buff = hash(&bin);
    mpz_from_bin(&buff[..hash_len(alg)])
}

/// `calculate_x`: H(salt || H(username ":" password)).
fn calculate_x(
    alg: SrpHashAlgorithm,
    salt: &[u8],
    username: &[u8],
    password: &[u8],
) -> BigUint {
    let mut ucp_hash_input = Vec::with_capacity(username.len() + 1 + password.len());
    ucp_hash_input.extend_from_slice(username);
    ucp_hash_input.push(b':');
    ucp_hash_input.extend_from_slice(password);
    let ucp_hash = hash(&ucp_hash_input);
    h_ns(alg, salt, &ucp_hash)
}

/// `update_hash_n` + `hash_num`: minimal big-endian bytes of `n`.
fn hash_num_bytes(alg: SrpHashAlgorithm, n: &BigUint) -> Vec<u8> {
    let bin = mpz_to_bin(n);
    let buff = hash(&bin);
    buff[..hash_len(alg)].to_vec()
}

/// `calculate_M`.
fn calculate_m(
    alg: SrpHashAlgorithm,
    ng: &(BigUint, BigUint),
    username: &[u8],
    s_bytes: &[u8],
    a: &BigUint,
    b: &BigUint,
    k: &[u8],
) -> [u8; SRP_MAX_HASH] {
    let h_n = hash_num_bytes(alg, &ng.0);
    let h_g = hash_num_bytes(alg, &ng.1);
    let h_i = hash(username);
    let h_xor: Vec<u8> = h_n.iter().zip(h_g.iter()).map(|(x, y)| x ^ y).collect();

    let mut ctx = Vec::new();
    ctx.extend_from_slice(&h_xor);
    ctx.extend_from_slice(&h_i);
    ctx.extend_from_slice(s_bytes);
    ctx.extend_from_slice(&mpz_to_bin(a));
    ctx.extend_from_slice(&mpz_to_bin(b));
    ctx.extend_from_slice(k);
    hash(&ctx)
}

/// `calculate_H_AMK`.
fn calculate_h_amk(alg: SrpHashAlgorithm, a: &BigUint, m: &[u8], k: &[u8]) -> [u8; SRP_MAX_HASH] {
    let _ = alg;
    let mut ctx = Vec::new();
    ctx.extend_from_slice(&mpz_to_bin(a));
    ctx.extend_from_slice(m);
    ctx.extend_from_slice(k);
    hash(&ctx)
}

/// `ng_2048_n_bytes`: the RFC 5054 2048-bit group modulus as bytes (used by
/// tests for the A ≡ 0 (mod N) safety check).
pub fn ng_2048_n_bytes() -> Vec<u8> {
    mpz_to_bin(&ng_pair(SrpNgType::Ng2048).0)
}
/// `SRP_Result` / error side of the C API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SrpError {
    /// `SRP_ERR`: RNG failure or the SRP-6a safety checks failed.
    Err,
}

type SrpResult<T> = Result<T, SrpError>;

/// `mpz_fill_random` + `srp_create_salted_verification_key`.
///
/// If `salt` is `None`, a fresh 16-byte random salt is generated with `rng`
/// (upstream: `*bytes_s == NULL` branch). Returns `(salt, verifier_bytes)`.
pub fn create_salted_verification_key(
    alg: SrpHashAlgorithm,
    ng_type: SrpNgType,
    username_for_verifier: &[u8],
    password: &[u8],
    salt: Option<&[u8]>,
    rng: &mut dyn SecureRand,
) -> SrpResult<(Vec<u8>, Vec<u8>)> {
    let ng = ng_pair(ng_type);
    let owned_salt;
    let salt: &[u8] = match salt {
        Some(s) => s,
        None => {
            // upstream fills 16 random bytes for the salt
            let mut s = [0u8; 16];
            if !rng.fill_buf(&mut s) {
                return Err(SrpError::Err);
            }
            owned_salt = s;
            &owned_salt
        }
    };
    let x = calculate_x(alg, salt, username_for_verifier, password);
    // v = g^x mod N
    let v = ng.1.modpow(&x, &ng.0);
    Ok((salt.to_vec(), mpz_to_bin(&v)))
}

/// `struct SRPVerifier` (server side).
#[derive(Debug, Clone)]
pub struct SrpVerifier {
    alg: SrpHashAlgorithm,
    #[allow(dead_code)] // kept 1:1 with struct SRPVerifier (ver->ng), unused after new()
    ng: (BigUint, BigUint),
    username: Vec<u8>,
    bytes_b: Vec<u8>,
    authenticated: bool,
    m: [u8; SRP_MAX_HASH],
    h_amk: [u8; SRP_MAX_HASH],
    session_key: [u8; SRP_MAX_HASH],
}

impl SrpVerifier {
    /// `srp_verifier_new`. `bytes_b == None` draws the server private key
    /// from `rng` (upstream: `mpz_fill_random`); a fixed key makes the whole
    /// handshake deterministic. On the SRP-6a safety check failure
    /// (`A ≡ 0 (mod N)`) this returns `Err(SrpError::Err)` and no B
    /// (upstream: NULL verifier / NULL bytes_B).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        alg: SrpHashAlgorithm,
        ng_type: SrpNgType,
        username: &[u8],
        bytes_s: &[u8],
        bytes_v: &[u8],
        bytes_a: &[u8],
        bytes_b: Option<&[u8]>,
        rng: &mut dyn SecureRand,
    ) -> SrpResult<SrpVerifier> {
        let ng = ng_pair(ng_type);
        let v = mpz_from_bin(bytes_v);
        let a = mpz_from_bin(bytes_a);

        // SRP-6a safety check: A mod N != 0
        if (&a % &ng.0).is_zero() {
            return Err(SrpError::Err);
        }

        let b = match bytes_b {
            Some(b) => mpz_from_bin(b),
            None => {
                let mut buf = [0u8; 32];
                if !rng.fill_buf(&mut buf) {
                    return Err(SrpError::Err);
                }
                mpz_from_bin(&buf)
            }
        };

        // k = H(N | N | g)
        let k = h_nn(alg, &ng.0, &ng.0, &ng.1).ok_or(SrpError::Err)?;

        // B = k*v + g^b mod N
        let tmp1 = mpz_mulm(&k, &v, &ng.0);
        let tmp2 = ng.1.modpow(&b, &ng.0);
        let b_pub = mpz_addm(&tmp1, &tmp2, &ng.0);

        // u = H(N | A | B)
        let u = h_nn(alg, &ng.0, &a, &b_pub).ok_or(SrpError::Err)?;

        // S = (A * (v^u))^b mod N
        let tmp1 = v.modpow(&u, &ng.0);
        let tmp2 = mpz_mulm(&a, &tmp1, &ng.0);
        let s = tmp2.modpow(&b, &ng.0);

        let session_key = {
            let h = hash_num_bytes(alg, &s);
            let mut key = [0u8; SRP_MAX_HASH];
            key.copy_from_slice(&h);
            key
        };

        let m = calculate_m(alg, &ng, username, bytes_s, &a, &b_pub, &session_key);
        let h_amk = calculate_h_amk(alg, &a, &m, &session_key);

        Ok(SrpVerifier {
            alg,
            ng,
            username: username.to_vec(),
            bytes_b: mpz_to_bin(&b_pub),
            authenticated: false,
            m,
            h_amk,
            session_key,
        })
    }

    /// `srp_verifier_is_authenticated`.
    pub fn is_authenticated(&self) -> bool {
        self.authenticated
    }

    /// `srp_verifier_get_username`.
    pub fn username(&self) -> &[u8] {
        &self.username
    }

    /// `srp_verifier_get_session_key`.
    pub fn session_key(&self) -> &[u8] {
        &self.session_key
    }

    /// `srp_verifier_get_session_key_length`.
    pub fn session_key_length(&self) -> usize {
        hash_len(self.alg)
    }

    /// `srp_verifier_verify_session` (without the out-pointer dance):
    /// returns the server proof `H_AMK` when `user_M` matches, `None` when
    /// the proof is wrong.
    pub fn verify_session(&mut self, user_m: &[u8]) -> Option<&[u8; SRP_MAX_HASH]> {
        if self.m.as_slice() == user_m {
            self.authenticated = true;
            Some(&self.h_amk)
        } else {
            None
        }
    }

    /// `bytes_B` out parameter of `srp_verifier_new`.
    pub fn bytes_b(&self) -> &[u8] {
        &self.bytes_b
    }
}

/// `struct SRPUser` (client side).
#[derive(Debug, Clone)]
pub struct SrpUser {
    alg: SrpHashAlgorithm,
    ng: (BigUint, BigUint),
    a: BigUint,
    a_pub: BigUint,
    authenticated: bool,
    username: Vec<u8>,
    username_verifier: Vec<u8>,
    password: Vec<u8>,
    m: [u8; SRP_MAX_HASH],
    h_amk: [u8; SRP_MAX_HASH],
    session_key: [u8; SRP_MAX_HASH],
}

impl SrpUser {
    /// `srp_user_new`.
    pub fn new(
        alg: SrpHashAlgorithm,
        ng_type: SrpNgType,
        username: &[u8],
        username_for_verifier: &[u8],
        password: &[u8],
    ) -> SrpUser {
        SrpUser {
            alg,
            ng: ng_pair(ng_type),
            a: BigUint::zero(),
            a_pub: BigUint::zero(),
            authenticated: false,
            username: username.to_vec(),
            username_verifier: username_for_verifier.to_vec(),
            password: password.to_vec(),
            m: [0; SRP_MAX_HASH],
            h_amk: [0; SRP_MAX_HASH],
            session_key: [0; SRP_MAX_HASH],
        }
    }

    /// `srp_user_start_authentication`. `bytes_a == None` draws the client
    /// private key from `rng` (upstream: `mpz_fill_random`). Returns
    /// `bytes_A`.
    pub fn start_authentication(
        &mut self,
        bytes_a: Option<&[u8]>,
        rng: &mut dyn SecureRand,
    ) -> SrpResult<Vec<u8>> {
        self.a = match bytes_a {
            Some(a) => mpz_from_bin(a),
            None => {
                let mut buf = [0u8; 32];
                if !rng.fill_buf(&mut buf) {
                    return Err(SrpError::Err);
                }
                mpz_from_bin(&buf)
            }
        };
        // A = g^a mod N
        self.a_pub = self.ng.1.modpow(&self.a, &self.ng.0);
        Ok(mpz_to_bin(&self.a_pub))
    }

    /// `srp_user_process_challenge`. Returns `bytes_M` (`None` if the
    /// SRP-6a safety check `B != 0 && u != 0` failed).
    pub fn process_challenge(
        &mut self,
        bytes_s: &[u8],
        bytes_b: &[u8],
    ) -> Option<Vec<u8>> {
        let b_pub = mpz_from_bin(bytes_b);

        // u = H(N | A | B)
        let u = h_nn(self.alg, &self.ng.0, &self.a_pub, &b_pub)?;

        // x = H(salt | H(user ":" password))
        let x = calculate_x(self.alg, bytes_s, &self.username_verifier, &self.password);

        // k = H(N | N | g)
        let k = h_nn(self.alg, &self.ng.0, &self.ng.0, &self.ng.1)?;

        // SRP-6a safety check
        if !b_pub.is_zero() && !u.is_zero() {
            // S = (B - k*(g^x))^(a + u*x) mod N
            let v = self.ng.1.modpow(&x, &self.ng.0);
            let tmp2 = &self.a + (&u * &x);
            let tmp3 = mpz_mulm(&k, &v, &self.ng.0);
            let tmp1 = mpz_subm(&b_pub, &tmp3, &self.ng.0);
            let s = tmp1.modpow(&tmp2, &self.ng.0);

            let session_key = hash_num_bytes(self.alg, &s);
            let mut key = [0u8; SRP_MAX_HASH];
            key.copy_from_slice(&session_key);
            self.session_key = key;

            self.m = calculate_m(
                self.alg,
                &self.ng,
                &self.username,
                bytes_s,
                &self.a_pub,
                &b_pub,
                &self.session_key,
            );
            self.h_amk = calculate_h_amk(self.alg, &self.a_pub, &self.m, &self.session_key);
            Some(self.m.to_vec())
        } else {
            None
        }
    }

    /// `srp_user_verify_session`.
    pub fn verify_session(&mut self, bytes_hamk: &[u8]) -> bool {
        if self.h_amk.as_slice() == bytes_hamk {
            self.authenticated = true;
            true
        } else {
            false
        }
    }

    /// `srp_user_is_authenticated`.
    pub fn is_authenticated(&self) -> bool {
        self.authenticated
    }

    /// `srp_user_get_username`.
    pub fn username(&self) -> &[u8] {
        &self.username
    }

    /// `srp_user_get_session_key`.
    pub fn session_key(&self) -> &[u8] {
        &self.session_key
    }

    /// `srp_user_get_session_key_length`.
    pub fn session_key_length(&self) -> usize {
        hash_len(self.alg)
    }

    /// `bytes_A` out parameter of `srp_user_start_authentication`.
    pub fn bytes_a(&self) -> Vec<u8> {
        mpz_to_bin(&self.a_pub)
    }
}

/// Debug helper (temporary).
pub struct NgDebug;
impl NgDebug {
    pub fn pair() -> (num_bigint::BigUint, num_bigint::BigUint) {
        ng_pair(SrpNgType::Ng2048)
    }
}
