//! E106-M3: Web Crypto (`crypto.subtle`, `CryptoKey`) over `ring`. `crypto.js`
//! is the API: it checks the algorithms and keys, keeps the key material and
//! reads and writes the key formats. The natives here only compute, on bytes:
//! `digest`, `hmac` / `hmacVerify`, `gcm`, `pbkdf2`, `hkdf`, `ecGenerate` /
//! `ecSign` / `ecVerify` (P-256, P-384), `edGenerate` / `edPublic` / `edSign` /
//! `edVerify` (Ed25519). A native returns `null` for an `OperationError` and
//! `undefined` for what `ring` cannot do (`NotSupportedError`).

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsResult, JsString, JsValue, NativeFunction, Source};
use ring::rand::SystemRandom;
use ring::signature::{self, EcdsaKeyPair, Ed25519KeyPair, KeyPair};
use ring::{aead, digest, hkdf, hmac, pbkdf2};

use crate::dom::blob::{array_buffer, bytes_of};
use crate::dom::type_err;

const SHIM: &str = include_str!("crypto.js");

/// Evaluate `crypto.js` with its natives, after `crypto` and `DOMException`.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "crypto shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| type_err("crypto shim is not a function"))?;
    let natives: [(NativeFunction, &str, usize); 12] = [
        (NativeFunction::from_fn_ptr(digest_of), "digest", 2),
        (NativeFunction::from_fn_ptr(hmac_sign), "hmac", 3),
        (NativeFunction::from_fn_ptr(hmac_verify), "hmacVerify", 4),
        (NativeFunction::from_fn_ptr(gcm), "gcm", 6),
        (NativeFunction::from_fn_ptr(pbkdf2_of), "pbkdf2", 5),
        (NativeFunction::from_fn_ptr(hkdf_of), "hkdf", 5),
        (NativeFunction::from_fn_ptr(ec_generate), "ecGenerate", 1),
        (NativeFunction::from_fn_ptr(ec_sign), "ecSign", 5),
        (NativeFunction::from_fn_ptr(ec_verify), "ecVerify", 5),
        (NativeFunction::from_fn_ptr(ed_generate), "edGenerate", 0),
        (NativeFunction::from_fn_ptr(ed_sign), "edSign", 2),
        (NativeFunction::from_fn_ptr(ed_verify), "edVerify", 3),
    ];
    let mut native = ObjectInitializer::new(ctx);
    for (f, name, n) in natives {
        native.function(f, JsString::from(name), n);
    }
    native.function(NativeFunction::from_fn_ptr(ed_public), js_string!("edPublic"), 1);
    let native = native.build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    Ok(())
}

fn bytes(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<Vec<u8>> {
    let v = args.get(i).cloned().unwrap_or_default();
    bytes_of(&v, ctx)?.ok_or_else(|| type_err("crypto: bytes expected"))
}

fn text(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    Ok(args.get(i).cloned().unwrap_or_default().to_string(ctx)?.to_std_string_escaped())
}

fn number(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<f64> {
    args.get(i).cloned().unwrap_or_default().to_number(ctx)
}

fn buffer(b: &[u8], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(array_buffer(b, ctx)?.into())
}

fn hmac_alg(hash: &str) -> Option<hmac::Algorithm> {
    Some(match hash {
        "SHA-1" => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-256" => hmac::HMAC_SHA256,
        "SHA-384" => hmac::HMAC_SHA384,
        "SHA-512" => hmac::HMAC_SHA512,
        _ => return None,
    })
}

/// `digest(hash, data)`.
fn digest_of(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let alg = match text(args, 0, ctx)?.as_str() {
        "SHA-1" => &digest::SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-256" => &digest::SHA256,
        "SHA-384" => &digest::SHA384,
        "SHA-512" => &digest::SHA512,
        _ => return Ok(JsValue::undefined()),
    };
    let data = bytes(args, 1, ctx)?;
    buffer(digest::digest(alg, &data).as_ref(), ctx)
}

/// `hmac(hash, key, data)`: the signature.
fn hmac_sign(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(alg) = hmac_alg(&text(args, 0, ctx)?) else { return Ok(JsValue::undefined()) };
    let (key, data) = (bytes(args, 1, ctx)?, bytes(args, 2, ctx)?);
    buffer(hmac::sign(&hmac::Key::new(alg, &key), &data).as_ref(), ctx)
}

/// `hmacVerify(hash, key, data, signature)`, in constant time.
fn hmac_verify(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(alg) = hmac_alg(&text(args, 0, ctx)?) else { return Ok(JsValue::undefined()) };
    let (key, data, sig) = (bytes(args, 1, ctx)?, bytes(args, 2, ctx)?, bytes(args, 3, ctx)?);
    Ok(hmac::verify(&hmac::Key::new(alg, &key), &data, &sig).is_ok().into())
}

/// `gcm(encrypt, key, iv, additionalData, data, tagBytes)`: AES-GCM with a
/// 96-bit IV. A shorter tag is the full tag's prefix when encrypting.
// shortcut: other IV lengths, and shorter tags when decrypting, are not in
// `ring`; give them a GHASH of our own if pages need them.
fn gcm(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let encrypt = args.first().is_some_and(JsValue::to_boolean);
    let (key, iv, aad, data) = (bytes(args, 1, ctx)?, bytes(args, 2, ctx)?, bytes(args, 3, ctx)?, bytes(args, 4, ctx)?);
    let tag = number(args, 5, ctx)? as usize;
    let alg = match key.len() {
        16 => &aead::AES_128_GCM,
        32 => &aead::AES_256_GCM,
        _ => return Ok(JsValue::undefined()), // 192-bit keys
    };
    let (Ok(nonce), Ok(key)) = (aead::Nonce::try_assume_unique_for_key(&iv), aead::UnboundKey::new(alg, &key)) else {
        return Ok(JsValue::undefined());
    };
    let key = aead::LessSafeKey::new(key);
    let aad = aead::Aad::from(aad);
    let mut data = data;
    if encrypt {
        let Ok(full) = key.seal_in_place_separate_tag(nonce, aad, &mut data) else { return Ok(JsValue::null()) };
        data.extend_from_slice(&full.as_ref()[..tag.min(16)]);
        return buffer(&data, ctx);
    }
    if tag != 16 {
        return Ok(JsValue::undefined());
    }
    match key.open_in_place(nonce, aad, &mut data) {
        Ok(plain) => buffer(plain, ctx),
        Err(_) => Ok(JsValue::null()),
    }
}

/// `pbkdf2(hash, password, salt, iterations, bytes)`.
fn pbkdf2_of(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let alg = match text(args, 0, ctx)?.as_str() {
        "SHA-1" => pbkdf2::PBKDF2_HMAC_SHA1,
        "SHA-256" => pbkdf2::PBKDF2_HMAC_SHA256,
        "SHA-384" => pbkdf2::PBKDF2_HMAC_SHA384,
        "SHA-512" => pbkdf2::PBKDF2_HMAC_SHA512,
        _ => return Ok(JsValue::undefined()),
    };
    let (password, salt) = (bytes(args, 1, ctx)?, bytes(args, 2, ctx)?);
    let Some(iterations) = std::num::NonZeroU32::new(number(args, 3, ctx)? as u32) else { return Ok(JsValue::null()) };
    let mut out = vec![0; number(args, 4, ctx)? as usize];
    pbkdf2::derive(alg, iterations, &salt, &password, &mut out);
    buffer(&out, ctx)
}

/// An HKDF output length (`ring` takes it as a key type).
struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

/// `hkdf(hash, key, salt, info, bytes)`; `null` past 255 hash lengths.
fn hkdf_of(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let alg = match text(args, 0, ctx)?.as_str() {
        "SHA-1" => hkdf::HKDF_SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-256" => hkdf::HKDF_SHA256,
        "SHA-384" => hkdf::HKDF_SHA384,
        "SHA-512" => hkdf::HKDF_SHA512,
        _ => return Ok(JsValue::undefined()),
    };
    let (key, salt, info) = (bytes(args, 1, ctx)?, bytes(args, 2, ctx)?, bytes(args, 3, ctx)?);
    let len = number(args, 4, ctx)? as usize;
    let prk = hkdf::Salt::new(alg, &salt).extract(&key);
    let mut out = vec![0; len];
    let info = [info.as_slice()];
    match prk.expand(&info, Len(len)).and_then(|okm| okm.fill(&mut out)) {
        Ok(()) => buffer(&out, ctx),
        Err(_) => Ok(JsValue::null()),
    }
}

/// The signing algorithm of `curve` with `hash`, if `ring` has it.
fn ec_signing(curve: &str, hash: &str) -> Option<&'static signature::EcdsaSigningAlgorithm> {
    match (curve, hash) {
        ("P-256", "SHA-256") => Some(&signature::ECDSA_P256_SHA256_FIXED_SIGNING),
        ("P-384", "SHA-384") => Some(&signature::ECDSA_P384_SHA384_FIXED_SIGNING),
        _ => None,
    }
}

/// `ecGenerate(curve)`: `[d, publicPoint]`.
fn ec_generate(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let curve = text(args, 0, ctx)?;
    let hash = if curve == "P-384" { "SHA-384" } else { "SHA-256" };
    let Some(alg) = ec_signing(&curve, hash) else { return Ok(JsValue::undefined()) };
    let rng = SystemRandom::new();
    let Ok(pkcs8) = EcdsaKeyPair::generate_pkcs8(alg, &rng) else { return Ok(JsValue::null()) };
    let Ok(pair) = EcdsaKeyPair::from_pkcs8(alg, pkcs8.as_ref(), &rng) else { return Ok(JsValue::null()) };
    let public = pair.public_key().as_ref().to_vec();
    // ring's PKCS#8 holds `d` in the first OCTET STRING of its ECPrivateKey:
    // tag 04, a length byte, then the scalar, whose size is half the point's.
    let size = (public.len() - 1) / 2;
    let d = find_octets(pkcs8.as_ref(), size).ok_or_else(|| type_err("crypto: no private key"))?;
    let pair = [buffer(&d, ctx)?, buffer(&public, ctx)?];
    Ok(JsArray::from_iter(pair, ctx).into())
}

/// The first `04 len` OCTET STRING of `len` bytes inside `der`.
fn find_octets(der: &[u8], len: usize) -> Option<Vec<u8>> {
    let at = der.windows(2).position(|w| w[0] == 0x04 && usize::from(w[1]) == len)?;
    der.get(at + 2..at + 2 + len).map(<[u8]>::to_vec)
}

/// `ecSign(curve, hash, d, publicPoint, data)`: `r || s`.
fn ec_sign(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (curve, hash) = (text(args, 0, ctx)?, text(args, 1, ctx)?);
    let Some(alg) = ec_signing(&curve, &hash) else { return Ok(JsValue::undefined()) };
    let (d, public, data) = (bytes(args, 2, ctx)?, bytes(args, 3, ctx)?, bytes(args, 4, ctx)?);
    let rng = SystemRandom::new();
    let Ok(pair) = EcdsaKeyPair::from_private_key_and_public_key(alg, &d, &public, &rng) else {
        return Ok(JsValue::null());
    };
    match pair.sign(&rng, &data) {
        Ok(sig) => buffer(sig.as_ref(), ctx),
        Err(_) => Ok(JsValue::null()),
    }
}

/// `r || s` as a DER `ECDSA-Sig-Value`, for `ring`'s ASN.1 verifiers.
fn der_signature(fixed: &[u8]) -> Vec<u8> {
    let int = |half: &[u8]| {
        let half = &half[half.iter().position(|&b| b != 0).unwrap_or(half.len() - 1)..];
        let mut out = vec![0x02];
        let pad = half[0] & 0x80 != 0;
        out.push((half.len() + usize::from(pad)) as u8);
        if pad {
            out.push(0);
        }
        out.extend_from_slice(half);
        out
    };
    let (r, s) = fixed.split_at(fixed.len() / 2);
    let body = [int(r), int(s)].concat();
    let mut out = vec![0x30];
    if body.len() >= 0x80 {
        out.push(0x81);
    }
    out.push(body.len() as u8);
    out.extend(body);
    out
}

/// `ecVerify(curve, hash, publicPoint, signature, data)`.
fn ec_verify(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (curve, hash) = (text(args, 0, ctx)?, text(args, 1, ctx)?);
    let (public, sig, data) = (bytes(args, 2, ctx)?, bytes(args, 3, ctx)?, bytes(args, 4, ctx)?);
    let size = if curve == "P-384" { 48 } else { 32 };
    let (alg, sig): (&dyn signature::VerificationAlgorithm, Vec<u8>) = match (curve.as_str(), hash.as_str()) {
        ("P-256", "SHA-256") => (&signature::ECDSA_P256_SHA256_FIXED, sig),
        ("P-384", "SHA-384") => (&signature::ECDSA_P384_SHA384_FIXED, sig),
        ("P-256", "SHA-384") | ("P-384", "SHA-256") if sig.len() != size * 2 => return Ok(false.into()),
        ("P-256", "SHA-384") => (&signature::ECDSA_P256_SHA384_ASN1, der_signature(&sig)),
        ("P-384", "SHA-256") => (&signature::ECDSA_P384_SHA256_ASN1, der_signature(&sig)),
        // shortcut: ring has no P-521 and no SHA-1 / SHA-512 ECDSA: NotSupportedError, until a crate that does is allowed.
        _ => return Ok(JsValue::undefined()),
    };
    Ok(signature::UnparsedPublicKey::new(alg, &public).verify(&data, &sig).is_ok().into())
}

/// `edGenerate()`: `[seed, publicKey]`.
fn ed_generate(_t: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut seed = [0u8; 32];
    if getrandom::fill(&mut seed).is_err() {
        return Ok(JsValue::null());
    }
    let Ok(pair) = Ed25519KeyPair::from_seed_unchecked(&seed) else { return Ok(JsValue::null()) };
    let pair = [buffer(&seed, ctx)?, buffer(pair.public_key().as_ref(), ctx)?];
    Ok(JsArray::from_iter(pair, ctx).into())
}

/// `edPublic(seed)`: the public key of a private one.
fn ed_public(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    match Ed25519KeyPair::from_seed_unchecked(&bytes(args, 0, ctx)?) {
        Ok(pair) => buffer(pair.public_key().as_ref(), ctx),
        Err(_) => Ok(JsValue::null()),
    }
}

fn ed_sign(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (seed, data) = (bytes(args, 0, ctx)?, bytes(args, 1, ctx)?);
    match Ed25519KeyPair::from_seed_unchecked(&seed) {
        Ok(pair) => buffer(pair.sign(&data).as_ref(), ctx),
        Err(_) => Ok(JsValue::null()),
    }
}

fn ed_verify(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (public, sig, data) = (bytes(args, 0, ctx)?, bytes(args, 1, ctx)?, bytes(args, 2, ctx)?);
    let key = signature::UnparsedPublicKey::new(&signature::ED25519, &public);
    Ok(key.verify(&data, &sig).is_ok().into())
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use starfish_net::{RouterLoader, Url};

    /// Console lines of `js` run as the page `https://page.test/`.
    fn run(js: &str) -> Vec<String> {
        let mut doc = starfish_html::parse(&format!("<body><script>{js}</script>"));
        let base = Url::parse("https://page.test/").unwrap();
        let out = crate::run_scripts(&mut doc, &base, &RouterLoader::new(), Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    /// Known answers: FIPS 180 (SHA-256 "abc"), RFC 4231-style HMAC, RFC 6070
    /// (PBKDF2), RFC 5869 test 1 (HKDF); and round trips where the answer
    /// is random (AES-GCM, ECDSA through JWK and PKCS#8, Ed25519).
    #[test]
    fn known_answers_and_round_trips() {
        let js = "const hex = (b) => Array.from(new Uint8Array(b), (x) => x.toString(16).padStart(2, '0')).join('');\
            const enc = (s) => new TextEncoder().encode(s);\
            const S = crypto.subtle;\
            (async () => {\
              console.log(hex(await S.digest('SHA-256', enc('abc'))));\
              const hk = await S.importKey('raw', enc('key'), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);\
              console.log(hex(await S.sign('HMAC', hk, enc('The quick brown fox jumps over the lazy dog'))));\
              const pb = await S.importKey('raw', enc('password'), 'PBKDF2', false, ['deriveBits']);\
              console.log(hex(await S.deriveBits({ name: 'PBKDF2', hash: 'SHA-1', salt: enc('salt'), iterations: 2 }, pb, 160)));\
              const ikm = await S.importKey('raw', new Uint8Array(22).fill(11), 'HKDF', false, ['deriveBits']);\
              const salt = Uint8Array.from({ length: 13 }, (_, i) => i), info = Uint8Array.from({ length: 10 }, (_, i) => 0xf0 + i);\
              console.log(hex(await S.deriveBits({ name: 'HKDF', hash: 'SHA-256', salt, info }, ikm, 336)));\
              const ak = await S.generateKey({ name: 'AES-GCM', length: 256 }, false, ['encrypt', 'decrypt']);\
              const iv = new Uint8Array(12);\
              const ct = await S.encrypt({ name: 'AES-GCM', iv, tagLength: 128 }, ak, enc('hello'));\
              console.log(new TextDecoder().decode(await S.decrypt({ name: 'AES-GCM', iv }, ak, ct)), ct.byteLength);\
              const ec = await S.generateKey({ name: 'ECDSA', namedCurve: 'P-384' }, true, ['sign', 'verify']);\
              const p8 = await S.exportKey('pkcs8', await S.importKey('jwk', await S.exportKey('jwk', ec.privateKey), { name: 'ECDSA', namedCurve: 'P-384' }, true, ['sign']));\
              const again = await S.importKey('pkcs8', p8, { name: 'ECDSA', namedCurve: 'P-384' }, false, ['sign']);\
              const e = { name: 'ECDSA', hash: 'SHA-384' };\
              console.log(await S.verify(e, ec.publicKey, await S.sign(e, again, enc('m')), enc('m')));\
              const ed = await S.generateKey('Ed25519', false, ['sign', 'verify']);\
              const sig = await S.sign('Ed25519', ed.privateKey, enc('x'));\
              console.log(await S.verify('Ed25519', ed.publicKey, sig, enc('x')), await S.verify('Ed25519', ed.publicKey, sig, enc('y')));\
              await S.encrypt({ name: 'AES-CBC', iv: new Uint8Array(16) }, await S.generateKey({ name: 'AES-CBC', length: 128 }, false, ['encrypt']), iv).catch((x) => console.log(x.name));\
            })();";
        assert_eq!(
            run(js),
            [
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8",
                "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957",
                "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865",
                "hello 21",
                "true",
                "true false",
                "NotSupportedError",
            ]
        );
    }

    #[test]
    fn fixed_signatures_become_der() {
        let mut fixed = vec![0u8; 64];
        fixed[31] = 1; // r = 1
        fixed[32] = 0x80; // s has its top bit set: a 0 goes before it
        let der = super::der_signature(&fixed);
        assert_eq!(&der[..5], &[0x30, 38, 0x02, 1, 1]);
        assert_eq!(&der[5..8], &[0x02, 33, 0]);
        assert_eq!(der.len(), 2 + 38);
    }
}
