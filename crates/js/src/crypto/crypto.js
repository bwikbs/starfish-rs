// E106-M3: Web Crypto — `crypto.subtle` (SubtleCrypto) and `CryptoKey`, over
// the natives of `crypto/mod.rs` (they compute; this checks algorithms and
// keys, and reads and writes the key formats). Keys: AES-CTR, AES-CBC,
// AES-GCM, AES-KW, HMAC, PBKDF2, HKDF, ECDSA, ECDH, Ed25519, X25519, RSA;
// what `ring` cannot compute (AES-CBC/CTR/KW, RSA, ECDH, X25519, P-521
// signatures) rejects with NotSupportedError once the arguments are checked.
(function (native) {
  'use strict';
  const g = globalThis;
  const def = Object.defineProperty;
  const TOKEN = Symbol('CryptoKey');
  const K = new WeakMap(); // CryptoKey → its slots
  const ex = (name, msg) => new g.DOMException(msg || name, name);
  const notSupported = (what) => ex('NotSupportedError', what || 'The algorithm is not supported.');
  const dataError = (what) => ex('DataError', what || 'The key data is not valid.');
  const syntax = (what) => ex('SyntaxError', what || 'Invalid key usages.');
  const opError = (what) => ex('OperationError', what || 'The operation failed.');
  const access = (what) => ex('InvalidAccessError', what || 'The key cannot be used for this operation.');
  const has = (o, k) => o !== null && typeof o === 'object' && o[k] !== undefined;

  // --- Bytes ---
  const isBuffer = (v) => v instanceof ArrayBuffer || ArrayBuffer.isView(v);
  function bytes(v, what) {
    if (v instanceof ArrayBuffer) return new Uint8Array(v.slice(0));
    if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength));
    throw new TypeError((what || 'The data') + ' is not a BufferSource.');
  }
  // A BufferSource argument, checked now and copied (`bytes`) once the
  // algorithm is normalized (its getters may change the buffer).
  function view(v, what) {
    if (!isBuffer(v)) throw new TypeError((what || 'The data') + ' is not a BufferSource.');
    return v;
  }
  const u8 = (ab) => new Uint8Array(ab);
  const buffer = (b) => b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength);
  const concat = (...parts) => {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) { out.set(p, at); at += p.length; }
    return out;
  };
  const equal = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);
  const random = (n) => g.crypto.getRandomValues(new Uint8Array(n));
  const B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';
  function b64url(b) {
    let s = '';
    for (let i = 0; i < b.length; i += 3) {
      const n = (b[i] << 16) | ((b[i + 1] || 0) << 8) | (b[i + 2] || 0);
      s += B64[(n >> 18) & 63] + B64[(n >> 12) & 63] + (i + 1 < b.length ? B64[(n >> 6) & 63] : '') + (i + 2 < b.length ? B64[n & 63] : '');
    }
    return s;
  }
  function unb64url(s) {
    if (typeof s !== 'string' || !/^[A-Za-z0-9_-]*$/.test(s) || s.length % 4 === 1) throw dataError('Not base64url.');
    const out = [];
    for (let i = 0; i < s.length; i += 4) {
      const c = [0, 1, 2, 3].map((j) => (i + j < s.length ? B64.indexOf(s[i + j]) : 0));
      const n = (c[0] << 18) | (c[1] << 12) | (c[2] << 6) | c[3];
      out.push((n >> 16) & 255);
      if (i + 2 < s.length) out.push((n >> 8) & 255);
      if (i + 3 < s.length) out.push(n & 255);
    }
    return new Uint8Array(out);
  }

  // --- DER, for spki and pkcs8 ---
  function tlv(b, at, end) {
    if (at + 2 > end) throw dataError();
    const tag = b[at];
    let len = b[at + 1], p = at + 2;
    if (len & 0x80) {
      const n = len & 0x7f;
      if (n < 1 || n > 3) throw dataError();
      len = 0;
      for (let i = 0; i < n; i++) len = len * 256 + b[p++];
    }
    if (p + len > end) throw dataError();
    return { tag, start: p, end: p + len };
  }
  function kids(b, t) {
    const out = [];
    for (let at = t.start; at < t.end; at = out[out.length - 1].end) out.push(tlv(b, at, t.end));
    return out;
  }
  const hex = (b, t) => Array.from(b.subarray(t.start, t.end), (x) => x.toString(16).padStart(2, '0')).join('');
  function der(tag, ...parts) {
    const body = concat(...parts);
    const n = body.length;
    const len = n < 0x80 ? [n] : n < 0x100 ? [0x81, n] : [0x82, n >> 8, n & 255];
    return concat(new Uint8Array([tag, ...len]), body);
  }
  const fromHex = (h) => new Uint8Array(h.match(/../g).map((x) => parseInt(x, 16)));
  const OID = {
    ec: '2a8648ce3d0201', 'P-256': '2a8648ce3d030107', 'P-384': '2b81040022', 'P-521': '2b81040023',
    Ed25519: '2b6570', X25519: '2b656e',
  };
  const oid = (name) => der(0x06, fromHex(OID[name]));
  // The SubjectPublicKeyInfo / PrivateKeyInfo of `der`: its algorithm OID, the
  // parameter OID (or null), and the key's bytes.
  function readInfo(b, isPrivate) {
    const top = tlv(b, 0, b.length);
    if (top.tag !== 0x30 || top.end !== b.length) throw dataError();
    const parts = kids(b, top);
    if (isPrivate) {
      if (parts.length < 3 || parts[0].tag !== 0x02) throw dataError();
      parts.shift();
    }
    const [alg, key] = parts;
    if (!alg || alg.tag !== 0x30 || !key) throw dataError();
    const ids = kids(b, alg);
    if (!ids.length || ids[0].tag !== 0x06) throw dataError();
    const param = ids[1] && ids[1].tag === 0x06 ? hex(b, ids[1]) : null;
    if (isPrivate ? key.tag !== 0x04 : key.tag !== 0x03 || b[key.start] !== 0) throw dataError();
    return { alg: hex(b, ids[0]), param, key: b.slice(key.start + (isPrivate ? 0 : 1), key.end) };
  }
  const spki = (algIds, pub) => der(0x30, der(0x30, ...algIds), der(0x03, new Uint8Array([0]), pub));
  const pkcs8 = (algIds, priv) => der(0x30, der(0x02, new Uint8Array([0])), der(0x30, ...algIds), der(0x04, priv));

  // --- WebIDL conversions ---
  function enforce(v, bits, what) {
    const n = Number(v);
    if (!Number.isFinite(n)) throw new TypeError((what || 'A number') + ' is not finite.');
    const t = Math.trunc(n);
    if (t < 0 || t > 2 ** bits - 1) throw new TypeError((what || 'A number') + ' is out of range.');
    return t;
  }
  function req(a, k) {
    if (a[k] === undefined) throw new TypeError("The algorithm's " + k + ' is missing.');
    return a[k];
  }
  const USAGES = ['encrypt', 'decrypt', 'sign', 'verify', 'deriveKey', 'deriveBits', 'wrapKey', 'unwrapKey'];
  function usagesOf(v) {
    if (v === null || typeof v !== 'object' || typeof v[Symbol.iterator] !== 'function') throw new TypeError('The key usages are not a sequence.');
    const list = Array.from(v, String);
    for (const u of list) if (!USAGES.includes(u)) throw new TypeError("'" + u + "' is not a key usage.");
    return list;
  }
  // The usages of `list` also in `allowed`, in the order of USAGES.
  const intersect = (list, allowed) => USAGES.filter((u) => list.includes(u) && allowed.includes(u));
  const onlyOf = (list, allowed) => {
    if (list.some((u) => !allowed.includes(u))) throw syntax();
  };
  const FORMATS = ['raw', 'spki', 'pkcs8', 'jwk'];
  function formatOf(f) {
    f = String(f);
    if (!FORMATS.includes(f)) throw new TypeError("'" + f + "' is not a key format.");
    return f;
  }
  function cryptoKey(k, what) {
    if (!K.has(k)) throw new TypeError((what || 'The key') + ' is not a CryptoKey.');
    return K.get(k);
  }

  // --- Algorithm normalization (§18.4) ---
  const NAMES = ['RSASSA-PKCS1-v1_5', 'RSA-PSS', 'RSA-OAEP', 'ECDSA', 'ECDH', 'Ed25519', 'X25519', 'AES-CTR', 'AES-CBC', 'AES-GCM', 'AES-KW', 'HMAC', 'SHA-1', 'SHA-256', 'SHA-384', 'SHA-512', 'HKDF', 'PBKDF2'];
  const hash = (v) => normalize('digest', v);
  const buf = (a, k) => bytes(req(a, k), "The algorithm's " + k);
  const P = {
    none: () => ({}),
    aesKeyGen: (a) => ({ length: enforce(req(a, 'length'), 16, 'length') }),
    hmacKey: (a) => ({ hash: hash(req(a, 'hash')), length: a.length === undefined ? undefined : enforce(a.length, 32, 'length') }),
    ecKey: (a) => ({ namedCurve: String(req(a, 'namedCurve')) }),
    rsaKeyGen: (a) => {
      const hashOf = hash(req(a, 'hash'));
      const modulusLength = enforce(req(a, 'modulusLength'), 32, 'modulusLength');
      const e = req(a, 'publicExponent');
      if (!(e instanceof Uint8Array)) throw new TypeError('publicExponent is not a Uint8Array.');
      return { hash: hashOf, modulusLength, publicExponent: new Uint8Array(e) };
    },
    rsaImport: (a) => ({ hash: hash(req(a, 'hash')) }),
    ecdsa: (a) => ({ hash: hash(req(a, 'hash')) }),
    rsaPss: (a) => ({ saltLength: enforce(req(a, 'saltLength'), 32, 'saltLength') }),
    rsaOaep: (a) => ({ label: a.label === undefined ? undefined : bytes(a.label) }),
    aesGcm: (a) => ({
      additionalData: a.additionalData === undefined ? undefined : bytes(a.additionalData),
      iv: buf(a, 'iv'),
      tagLength: a.tagLength === undefined ? undefined : enforce(a.tagLength, 8, 'tagLength'),
    }),
    aesCbc: (a) => ({ iv: buf(a, 'iv') }),
    aesCtr: (a) => ({ counter: buf(a, 'counter'), length: enforce(req(a, 'length'), 8, 'length') }),
    pbkdf2: (a) => ({ hash: hash(req(a, 'hash')), iterations: enforce(req(a, 'iterations'), 32, 'iterations'), salt: buf(a, 'salt') }),
    hkdf: (a) => ({ hash: hash(req(a, 'hash')), info: buf(a, 'info'), salt: buf(a, 'salt') }),
    ecdh: (a) => ({ public: (cryptoKey(req(a, 'public'), 'public'), a.public) }),
    aesLength: (a) => ({ length: enforce(req(a, 'length'), 16, 'length') }),
  };
  const AES = ['AES-CTR', 'AES-CBC', 'AES-GCM', 'AES-KW'];
  const RSA = ['RSASSA-PKCS1-v1_5', 'RSA-PSS', 'RSA-OAEP'];
  const table = (pairs) => Object.fromEntries(pairs);
  const REG = {
    digest: table(['SHA-1', 'SHA-256', 'SHA-384', 'SHA-512'].map((n) => [n, P.none])),
    generateKey: table([...RSA.map((n) => [n, P.rsaKeyGen]), ['ECDSA', P.ecKey], ['ECDH', P.ecKey], ['Ed25519', P.none], ['X25519', P.none], ...AES.map((n) => [n, P.aesKeyGen]), ['HMAC', P.hmacKey]]),
    importKey: table([...RSA.map((n) => [n, P.rsaImport]), ['ECDSA', P.ecKey], ['ECDH', P.ecKey], ['Ed25519', P.none], ['X25519', P.none], ...AES.map((n) => [n, P.none]), ['HMAC', P.hmacKey], ['HKDF', P.none], ['PBKDF2', P.none]]),
    sign: table([['RSASSA-PKCS1-v1_5', P.none], ['RSA-PSS', P.rsaPss], ['ECDSA', P.ecdsa], ['Ed25519', P.none], ['HMAC', P.none]]),
    encrypt: table([['RSA-OAEP', P.rsaOaep], ['AES-CTR', P.aesCtr], ['AES-CBC', P.aesCbc], ['AES-GCM', P.aesGcm]]),
    deriveBits: table([['ECDH', P.ecdh], ['X25519', P.ecdh], ['HKDF', P.hkdf], ['PBKDF2', P.pbkdf2]]),
    getKeyLength: table([...AES.map((n) => [n, P.aesLength]), ['HMAC', P.hmacKey], ['HKDF', P.none], ['PBKDF2', P.none]]),
    wrapKey: table([['AES-KW', P.none]]),
  };
  REG.verify = REG.sign;
  REG.decrypt = REG.encrypt;
  REG.unwrapKey = REG.wrapKey;
  function normalize(op, alg) {
    if (alg === null || (typeof alg !== 'object' && typeof alg !== 'function')) alg = { name: String(alg) };
    if (alg.name === undefined) throw new TypeError('The algorithm has no name.');
    const wanted = String(alg.name).toUpperCase();
    const name = NAMES.find((n) => n.toUpperCase() === wanted);
    const params = name && REG[op][name];
    if (!params) throw notSupported("'" + alg.name + "' is not supported for " + op + '.');
    return Object.assign({ name }, params(alg));
  }

  // --- CryptoKey ---
  class CryptoKey {
    constructor() { if (arguments[0] !== TOKEN) throw new TypeError('Illegal constructor'); }
    get type() { return cryptoKey(this).type; }
    get extractable() { return cryptoKey(this).extractable; }
    get algorithm() { return cryptoKey(this).algorithmObj; }
    get usages() { return cryptoKey(this).usagesObj; }
  }
  // A KeyAlgorithm as script sees it (a fresh copy, cached on the key).
  function algorithmObject(a) {
    const o = {};
    for (const [k, v] of Object.entries(a)) {
      if (v === undefined) continue;
      o[k] = v instanceof Uint8Array ? new Uint8Array(v) : v !== null && typeof v === 'object' ? { name: v.name } : v;
    }
    return o;
  }
  function newKey(type, extractable, algorithm, usages, material) {
    const k = new CryptoKey(TOKEN);
    K.set(k, { type, extractable: !!extractable, algorithm, usages, material, algorithmObj: algorithmObject(algorithm), usagesObj: usages.slice() });
    return k;
  }
  // `key` may do `usage` with algorithm `name`.
  function usable(key, name, usage) {
    const s = cryptoKey(key);
    if (s.algorithm.name !== name) throw access('The key is for ' + s.algorithm.name + ', not ' + name + '.');
    if (!s.usages.includes(usage)) throw access("The key cannot be used to '" + usage + "'.");
    return s;
  }

  // --- Curves ---
  const SIZES = { 'P-256': 32, 'P-384': 48, 'P-521': 66 };
  const curveOf = (oidHex) => Object.keys(SIZES).find((c) => OID[c] === oidHex);
  const ecAlgIds = (curve) => [oid('ec'), oid(curve)];
  // y² = x³ − 3x + b (mod p), for points given compressed (public data).
  const CURVES = {
    'P-256': { p: 2n ** 256n - 2n ** 224n + 2n ** 192n + 2n ** 96n - 1n, b: 0x5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604bn },
    'P-384': { p: 2n ** 384n - 2n ** 128n - 2n ** 96n + 2n ** 32n - 1n, b: 0xb3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aefn },
    'P-521': { p: 2n ** 521n - 1n, b: 0x51953eb9618e1c9a1f929a21a0b68540eea2da725b99b315f3b8b489918ef109e156193951ec7e937b1652c0bd3bb1bf073573df883d2c34f1ef451fd46b503f00n },
  };
  const toBig = (b) => b.reduce((n, x) => (n << 8n) | BigInt(x), 0n);
  function fromBig(n, size) {
    const out = new Uint8Array(size);
    for (let i = size - 1; i >= 0; i--, n >>= 8n) out[i] = Number(n & 255n);
    return out;
  }
  function modpow(b, e, m) {
    let r = 1n;
    for (b %= m; e > 0n; e >>= 1n, b = (b * b) % m) if (e & 1n) r = (r * b) % m;
    return r;
  }
  // The uncompressed form of point `p` on `curve`.
  function ecPoint(curve, p) {
    const size = SIZES[curve];
    if (p.length === 1 + size && (p[0] === 2 || p[0] === 3)) {
      const { p: q, b } = CURVES[curve];
      const x = toBig(p.subarray(1));
      if (x >= q) throw dataError('Not a point on ' + curve + '.');
      const rhs = (((((x * x) % q) * x - 3n * x + b) % q) + q) % q;
      let y = modpow(rhs, (q + 1n) / 4n, q); // p ≡ 3 (mod 4)
      if ((y * y) % q !== rhs) throw dataError('Not a point on ' + curve + '.');
      if (Number(y & 1n) !== (p[0] & 1)) y = q - y;
      return concat(new Uint8Array([4]), p.subarray(1), fromBig(y, size));
    }
    if (p.length !== 1 + 2 * size || p[0] !== 4) throw dataError('Not a point on ' + curve + '.');
    return p;
  }
  const HASH_BITS = { 'SHA-1': 160, 'SHA-256': 256, 'SHA-384': 384, 'SHA-512': 512 };
  const BLOCK_BITS = { 'SHA-1': 512, 'SHA-256': 512, 'SHA-384': 1024, 'SHA-512': 1024 };

  // --- JWK checks shared by the importers ---
  function jwkCommon(jwk, kty, usages, extractable, use) {
    if (jwk.kty !== kty) throw dataError("The JWK's kty is not " + kty + '.');
    if (jwk.use !== undefined && usages.length && jwk.use !== use) throw dataError("The JWK's use is not " + use + '.');
    if (jwk.key_ops !== undefined) {
      if (!Array.isArray(jwk.key_ops) || new Set(jwk.key_ops).size !== jwk.key_ops.length) throw dataError("The JWK's key_ops are not valid.");
      if (usages.some((u) => !jwk.key_ops.includes(u))) throw dataError("The JWK's key_ops do not have every usage.");
    }
    if (jwk.ext === false && extractable) throw dataError('The JWK is not extractable.');
  }
  const jwkOps = (s, jwk) => Object.assign(jwk, { key_ops: s.usages.slice(), ext: s.extractable });

  // --- Algorithms: generate, import, export ---
  const AES_USAGES = ['encrypt', 'decrypt', 'wrapKey', 'unwrapKey'];
  const aesUsages = (name) => (name === 'AES-KW' ? ['wrapKey', 'unwrapKey'] : AES_USAGES);
  const aesJwkAlg = (name, bits) => 'A' + bits + name.slice(4); // A128GCM, A256KW, …
  const hmacJwkAlg = (h) => 'HS' + h.slice(4);
  const IMPORT = {}, EXPORT = {}, GENERATE = {};

  for (const name of AES) {
    GENERATE[name] = (a, extractable, usages) => {
      onlyOf(usages, aesUsages(name));
      if (![128, 192, 256].includes(a.length)) throw opError('An AES key is 128, 192 or 256 bits.');
      return newKey('secret', extractable, { name, length: a.length }, intersect(usages, aesUsages(name)), random(a.length / 8));
    };
    IMPORT[name] = (format, data, a, extractable, usages) => {
      onlyOf(usages, aesUsages(name));
      let k;
      if (format === 'raw') k = data;
      else if (format === 'jwk') {
        jwkCommon(data, 'oct', usages, extractable, 'enc');
        k = unb64url(req2(data, 'k'));
        if (data.alg !== undefined && data.alg !== aesJwkAlg(name, k.length * 8)) throw dataError("The JWK's alg does not match.");
      } else throw notSupported('AES keys are raw or jwk.');
      if (![16, 24, 32].includes(k.length)) throw dataError('An AES key is 128, 192 or 256 bits.');
      return newKey('secret', extractable, { name, length: k.length * 8 }, intersect(usages, aesUsages(name)), k);
    };
    EXPORT[name] = (format, s) => {
      if (format === 'raw') return buffer(s.material);
      if (format === 'jwk') return jwkOps(s, { kty: 'oct', k: b64url(s.material), alg: aesJwkAlg(name, s.material.length * 8) });
      throw notSupported('AES keys are raw or jwk.');
    };
  }
  function req2(o, k) {
    if (typeof o[k] !== 'string') throw dataError("The JWK's " + k + ' is missing.');
    return o[k];
  }

  GENERATE.HMAC = (a, extractable, usages) => {
    onlyOf(usages, ['sign', 'verify']);
    const length = a.length === undefined ? BLOCK_BITS[a.hash.name] : a.length;
    if (length === 0) throw opError('An HMAC key has a length.');
    const k = random(Math.ceil(length / 8));
    if (length % 8) k[k.length - 1] &= 0xff << (8 - (length % 8));
    return newKey('secret', extractable, { name: 'HMAC', hash: a.hash, length }, intersect(usages, ['sign', 'verify']), k);
  };
  IMPORT.HMAC = (format, data, a, extractable, usages) => {
    onlyOf(usages, ['sign', 'verify']);
    let k;
    if (format === 'raw') k = data;
    else if (format === 'jwk') {
      jwkCommon(data, 'oct', usages, extractable, 'sig');
      k = unb64url(req2(data, 'k'));
      if (data.alg !== undefined && data.alg !== hmacJwkAlg(a.hash.name)) throw dataError("The JWK's alg does not match.");
    } else throw notSupported('HMAC keys are raw or jwk.');
    if (!k.length) throw dataError('An HMAC key has bytes.');
    let length = k.length * 8;
    if (a.length !== undefined) {
      if (a.length > length || a.length <= length - 8) throw dataError('The length does not match the key.');
      length = a.length;
    }
    return newKey('secret', extractable, { name: 'HMAC', hash: a.hash, length }, intersect(usages, ['sign', 'verify']), k);
  };
  EXPORT.HMAC = (format, s) => {
    if (format === 'raw') return buffer(s.material);
    if (format === 'jwk') return jwkOps(s, { kty: 'oct', k: b64url(s.material), alg: hmacJwkAlg(s.algorithm.hash.name) });
    throw notSupported('HMAC keys are raw or jwk.');
  };

  for (const name of ['PBKDF2', 'HKDF']) {
    IMPORT[name] = (format, data, a, extractable, usages) => {
      if (format !== 'raw') throw notSupported(name + ' keys are raw.');
      onlyOf(usages, ['deriveKey', 'deriveBits']);
      if (extractable) throw syntax(name + ' keys cannot be extractable.');
      return newKey('secret', false, { name }, intersect(usages, ['deriveKey', 'deriveBits']), data);
    };
  }

  // ECDSA and ECDH keys: { d (private), pub }.
  function ecUsages(name, isPrivate) {
    if (name === 'ECDSA') return isPrivate ? ['sign'] : ['verify'];
    return isPrivate ? ['deriveKey', 'deriveBits'] : [];
  }
  for (const name of ['ECDSA', 'ECDH']) {
    GENERATE[name] = (a, extractable, usages) => {
      onlyOf(usages, ecUsages(name, true).concat(ecUsages(name, false)));
      if (!SIZES[a.namedCurve]) throw notSupported("The curve '" + a.namedCurve + "' is not supported.");
      if (!intersect(usages, ecUsages(name, true)).length) throw syntax('A private key needs usages.');
      const pair = native.ecGenerate(a.namedCurve); // (an ECDH key is a point too)
      if (pair === undefined) throw notSupported(a.namedCurve + ' keys cannot be made here.');
      if (pair === null) throw opError();
      const [d, pub] = pair.map(u8);
      const alg = { name, namedCurve: a.namedCurve };
      return {
        publicKey: newKey('public', true, alg, intersect(usages, ecUsages(name, false)), { pub }),
        privateKey: newKey('private', extractable, alg, intersect(usages, ecUsages(name, true)), { d, pub }),
      };
    };
    IMPORT[name] = (format, data, a, extractable, usages) => {
      const curve = a.namedCurve;
      let isPrivate = format === 'pkcs8' || (format === 'jwk' && data.d !== undefined);
      onlyOf(usages, ecUsages(name, isPrivate));
      if (!SIZES[curve]) throw notSupported("The curve '" + curve + "' is not supported.");
      const size = SIZES[curve];
      let m;
      if (format === 'raw') m = { pub: ecPoint(curve, data) };
      else if (format === 'spki') {
        const info = readInfo(data, false);
        if (info.alg !== OID.ec || curveOf(info.param) !== curve) throw dataError('The key is not on ' + curve + '.');
        m = { pub: ecPoint(curve, info.key) };
      } else if (format === 'pkcs8') {
        const info = readInfo(data, true);
        if (info.alg !== OID.ec || curveOf(info.param) !== curve) throw dataError('The key is not on ' + curve + '.');
        const inner = tlv(info.key, 0, info.key.length);
        const fields = kids(info.key, inner);
        const d = fields.find((f) => f.tag === 0x04);
        const pubField = fields.find((f) => f.tag === 0xa1);
        if (inner.tag !== 0x30 || !d) throw dataError();
        if (!pubField) throw notSupported('A private key without its public key is not supported.');
        const bits = tlv(info.key, pubField.start, pubField.end);
        m = { d: info.key.slice(d.start, d.end), pub: ecPoint(curve, info.key.slice(bits.start + 1, bits.end)) };
      } else {
        jwkCommon(data, 'EC', usages, extractable, name === 'ECDSA' ? 'sig' : 'enc');
        if (data.crv !== curve) throw dataError("The JWK's curve is not " + curve + '.');
        const x = unb64url(req2(data, 'x')), y = unb64url(req2(data, 'y'));
        if (x.length !== size || y.length !== size) throw dataError();
        if (name === 'ECDSA' && data.alg !== undefined && data.alg !== { 'P-256': 'ES256', 'P-384': 'ES384', 'P-521': 'ES512' }[curve]) throw dataError("The JWK's alg does not match.");
        m = { pub: concat(new Uint8Array([4]), x, y) };
        if (data.d !== undefined) {
          m.d = unb64url(req2(data, 'd'));
          if (m.d.length !== size) throw dataError();
        }
      }
      if (m.d && m.d.length !== size) throw dataError();
      isPrivate = !!m.d;
      return newKey(isPrivate ? 'private' : 'public', extractable, { name, namedCurve: curve }, intersect(usages, ecUsages(name, isPrivate)), m);
    };
    EXPORT[name] = (format, s) => {
      const curve = s.algorithm.namedCurve, m = s.material;
      if (format === 'raw' || format === 'spki') {
        if (s.type !== 'public') throw access('Only a public key is ' + format + '.');
        return buffer(format === 'raw' ? m.pub : spki(ecAlgIds(curve), m.pub));
      }
      if (format === 'pkcs8') {
        if (s.type !== 'private') throw access('Only a private key is pkcs8.');
        const ec = der(0x30, der(0x02, new Uint8Array([1])), der(0x04, m.d), der(0xa1, der(0x03, new Uint8Array([0]), m.pub)));
        return buffer(pkcs8(ecAlgIds(curve), ec));
      }
      const size = SIZES[curve];
      const jwk = { kty: 'EC', crv: curve, x: b64url(m.pub.subarray(1, 1 + size)), y: b64url(m.pub.subarray(1 + size)) };
      if (m.d) jwk.d = b64url(m.d);
      return jwkOps(s, jwk);
    };
  }

  // Ed25519 and X25519 keys: { d (the private key), pub }.
  function okpUsages(name, isPrivate) {
    if (name === 'Ed25519') return isPrivate ? ['sign'] : ['verify'];
    return isPrivate ? ['deriveKey', 'deriveBits'] : [];
  }
  for (const name of ['Ed25519', 'X25519']) {
    GENERATE[name] = (a, extractable, usages) => {
      onlyOf(usages, okpUsages(name, true).concat(okpUsages(name, false)));
      if (!intersect(usages, okpUsages(name, true)).length) throw syntax('A private key needs usages.');
      if (name === 'X25519') throw notSupported('X25519 keys cannot be made here.');
      const pair = native.edGenerate();
      if (!pair) throw opError();
      const [d, pub] = pair.map(u8);
      return {
        publicKey: newKey('public', true, { name }, intersect(usages, okpUsages(name, false)), { pub }),
        privateKey: newKey('private', extractable, { name }, intersect(usages, okpUsages(name, true)), { d, pub }),
      };
    };
    IMPORT[name] = (format, data, a, extractable, usages) => {
      const isPrivate = format === 'pkcs8' || (format === 'jwk' && data.d !== undefined);
      onlyOf(usages, okpUsages(name, isPrivate));
      const key32 = (b) => {
        if (b.length !== 32) throw dataError('The key is not 32 bytes.');
        return b;
      };
      let m;
      if (format === 'raw') m = { pub: key32(data) };
      else if (format === 'spki') {
        const info = readInfo(data, false);
        if (info.alg !== OID[name] || info.param !== null) throw dataError('The key is not ' + name + '.');
        m = { pub: key32(info.key) };
      } else if (format === 'pkcs8') {
        const info = readInfo(data, true);
        if (info.alg !== OID[name] || info.param !== null) throw dataError('The key is not ' + name + '.');
        const inner = tlv(info.key, 0, info.key.length);
        if (inner.tag !== 0x04) throw dataError();
        m = { d: key32(info.key.slice(inner.start, inner.end)) };
      } else {
        jwkCommon(data, 'OKP', usages, extractable, name === 'Ed25519' ? 'sig' : 'enc');
        if (data.crv !== name) throw dataError("The JWK's curve is not " + name + '.');
        if (name === 'Ed25519' && data.alg !== undefined && data.alg !== 'Ed25519' && data.alg !== 'EdDSA') throw dataError("The JWK's alg does not match.");
        m = { pub: key32(unb64url(req2(data, 'x'))) };
        if (data.d !== undefined) m.d = key32(unb64url(req2(data, 'd')));
      }
      if (m.d && name === 'Ed25519') {
        const pub = u8(native.edPublic(m.d));
        if (m.pub && !equal(m.pub, pub)) throw dataError('The public key does not match the private key.');
        m.pub = pub;
      }
      return newKey(m.d ? 'private' : 'public', extractable, { name }, intersect(usages, okpUsages(name, !!m.d)), m);
    };
    EXPORT[name] = (format, s) => {
      const m = s.material;
      if (format === 'raw' || format === 'spki') {
        if (s.type !== 'public') throw access('Only a public key is ' + format + '.');
        return buffer(format === 'raw' ? m.pub : spki([oid(name)], m.pub));
      }
      if (format === 'pkcs8') {
        if (s.type !== 'private') throw access('Only a private key is pkcs8.');
        return buffer(pkcs8([oid(name)], der(0x04, m.d)));
      }
      if (!m.pub) throw notSupported('The public key of this X25519 key is not known.');
      const jwk = { kty: 'OKP', crv: name, x: b64url(m.pub) };
      if (m.d) jwk.d = b64url(m.d);
      if (name === 'Ed25519') jwk.alg = 'Ed25519';
      return jwkOps(s, jwk);
    };
  }

  for (const name of RSA) {
    const pairUsages = name === 'RSA-OAEP' ? [['encrypt', 'wrapKey'], ['decrypt', 'unwrapKey']] : [['verify'], ['sign']];
    GENERATE[name] = (a, extractable, usages) => {
      onlyOf(usages, pairUsages[0].concat(pairUsages[1]));
      const e = a.publicExponent;
      if (!(equal(e, [1, 0, 1]) || equal(e, [3]))) throw opError('The public exponent is not 3 or 65537.');
      if (!intersect(usages, pairUsages[1]).length) throw syntax('A private key needs usages.');
      throw notSupported('RSA keys cannot be made here.');
    };
    IMPORT[name] = (format, data, a, extractable, usages) => {
      const isPrivate = format === 'pkcs8' || (format === 'jwk' && data.d !== undefined);
      onlyOf(usages, pairUsages[isPrivate ? 1 : 0]);
      if (format === 'raw') throw notSupported('RSA keys are spki, pkcs8 or jwk.');
      throw notSupported('RSA keys are not supported here.');
    };
  }

  // --- The operations ---
  function sign(a, s, data) {
    if (a.name === 'HMAC') return native.hmac(s.algorithm.hash.name, s.material, data);
    if (s.type !== 'private') throw access('Only a private key signs.');
    let sig;
    if (a.name === 'ECDSA') sig = native.ecSign(s.algorithm.namedCurve, a.hash.name, s.material.d, s.material.pub, data);
    else if (a.name === 'Ed25519') sig = native.edSign(s.material.d, data);
    if (sig === undefined) throw notSupported();
    if (sig === null) throw opError();
    return sig;
  }
  function verify(a, s, sig, data) {
    if (a.name === 'HMAC') return native.hmacVerify(s.algorithm.hash.name, s.material, data, sig);
    if (s.type !== 'public') throw access('Only a public key verifies.');
    let ok;
    if (a.name === 'ECDSA') ok = native.ecVerify(s.algorithm.namedCurve, a.hash.name, s.material.pub, sig, data);
    else if (a.name === 'Ed25519') ok = sig.length === 64 && native.edVerify(s.material.pub, sig, data);
    if (ok === undefined) throw notSupported();
    return ok;
  }
  const TAGS = [32, 64, 96, 104, 112, 120, 128];
  function crypt(encrypt, a, s, data) {
    if (a.name === 'AES-GCM') {
      const tag = a.tagLength === undefined ? 128 : a.tagLength;
      if (!TAGS.includes(tag)) throw opError('The tag length is not valid.');
      if (!encrypt && data.length < tag / 8) throw opError('The data is shorter than its tag.');
      const out = native.gcm(encrypt, s.material, a.iv, a.additionalData || new Uint8Array(0), data, tag / 8);
      if (out === undefined) throw notSupported('This AES-GCM IV, tag or key length is not supported here.');
      if (out === null) throw opError();
      return out;
    }
    if (a.name === 'AES-CBC' && a.iv.length !== 16) throw opError('The IV is not 16 bytes.');
    if (a.name === 'AES-CTR' && (a.counter.length !== 16 || a.length === 0 || a.length > 128)) throw opError('The counter is not valid.');
    if (a.name === 'RSA-OAEP' && s.type !== (encrypt ? 'public' : 'private')) throw access();
    throw notSupported(a.name + ' is not supported here.');
  }
  function deriveBits(a, s, length) {
    if (a.name === 'ECDH' || a.name === 'X25519') {
      const p = cryptoKey(a.public);
      if (s.type !== 'private' || p.type !== 'public') throw access('ECDH needs a private and a public key.');
      if (p.algorithm.name !== s.algorithm.name || p.algorithm.namedCurve !== s.algorithm.namedCurve) throw access('The keys are of different curves.');
      throw notSupported(a.name + ' is not supported here.');
    }
    if (length === null || length === undefined) throw opError('The length is missing.');
    if (length % 8) throw opError('The length is not a multiple of 8.');
    let out;
    if (a.name === 'PBKDF2') {
      if (a.iterations === 0) throw opError('Iterations cannot be 0.');
      out = native.pbkdf2(a.hash.name, s.material, a.salt, a.iterations, length / 8);
    } else out = native.hkdf(a.hash.name, s.material, a.salt, a.info, length / 8);
    if (out === null || out === undefined) throw opError();
    return out;
  }
  // The length of the key `a` (getKeyLength), or null.
  function keyLength(a) {
    if (AES.includes(a.name)) {
      if (![128, 192, 256].includes(a.length)) throw opError('An AES key is 128, 192 or 256 bits.');
      return a.length;
    }
    if (a.name === 'HMAC') {
      if (a.length === 0) throw new TypeError('An HMAC key has a length.');
      return a.length === undefined ? BLOCK_BITS[a.hash.name] : a.length;
    }
    return null;
  }
  function importKey(format, data, a, extractable, usages) {
    const key = IMPORT[a.name](format, data, a, extractable, usages);
    const s = cryptoKey(key);
    if ((s.type === 'secret' || s.type === 'private') && !s.usages.length) throw syntax('A secret or private key needs usages.');
    return key;
  }
  function exportKey(format, key) {
    const s = cryptoKey(key);
    if (!EXPORT[s.algorithm.name]) throw notSupported(s.algorithm.name + ' keys cannot be exported.');
    if (!s.extractable) throw access('The key is not extractable.');
    return EXPORT[s.algorithm.name](format, s);
  }
  const keyData = (format, data) => {
    if (format === 'jwk') {
      if (data === null || typeof data !== 'object' || isBuffer(data)) throw new TypeError('A JWK is a dictionary.');
      return data;
    }
    return bytes(data, 'The key data');
  };
  const needs = (args, n, what) => {
    if (args.length < n) throw new TypeError("Failed to execute '" + what + "' on 'SubtleCrypto': " + n + ' arguments required.');
  };
  // Run `f` as the promise the operation returns.
  const run = (f) => new Promise((resolve) => resolve(f()));
  const SUBTLE = Symbol('SubtleCrypto');

  class SubtleCrypto {
    constructor() { if (arguments[0] !== SUBTLE) throw new TypeError('Illegal constructor'); }
    digest(algorithm, data) {
      const args = arguments;
      return run(() => {
        needs(args, 2, 'digest');
        view(data);
        const a = normalize('digest', algorithm);
        return native.digest(a.name, bytes(data));
      });
    }
    generateKey(algorithm, extractable, keyUsages) {
      const args = arguments;
      return run(() => {
        needs(args, 3, 'generateKey');
        const usages = usagesOf(keyUsages);
        const a = normalize('generateKey', algorithm);
        const out = GENERATE[a.name](a, !!extractable, usages);
        if (out instanceof CryptoKey) {
          if (!cryptoKey(out).usages.length) throw syntax('A key needs usages.');
        } else if (!cryptoKey(out.privateKey).usages.length) throw syntax('A private key needs usages.');
        return out;
      });
    }
    importKey(format, keyDataArg, algorithm, extractable, keyUsages) {
      const args = arguments;
      return run(() => {
        needs(args, 5, 'importKey');
        const f = formatOf(format);
        if (f !== 'jwk') view(keyDataArg, 'The key data');
        const usages = usagesOf(keyUsages);
        const a = normalize('importKey', algorithm);
        return importKey(f, keyData(f, keyDataArg), a, !!extractable, usages);
      });
    }
    exportKey(format, key) {
      const args = arguments;
      return run(() => {
        needs(args, 2, 'exportKey');
        const f = formatOf(format);
        cryptoKey(key);
        return exportKey(f, key);
      });
    }
    sign(algorithm, key, data) {
      const args = arguments;
      return run(() => {
        needs(args, 3, 'sign');
        cryptoKey(key);
        view(data);
        const a = normalize('sign', algorithm);
        return sign(a, usable(key, a.name, 'sign'), bytes(data));
      });
    }
    verify(algorithm, key, signature, data) {
      const args = arguments;
      return run(() => {
        needs(args, 4, 'verify');
        cryptoKey(key);
        view(signature, 'The signature');
        view(data);
        const a = normalize('verify', algorithm);
        return verify(a, usable(key, a.name, 'verify'), bytes(signature), bytes(data));
      });
    }
    encrypt(algorithm, key, data) {
      const args = arguments;
      return run(() => {
        needs(args, 3, 'encrypt');
        cryptoKey(key);
        view(data);
        const a = normalize('encrypt', algorithm);
        return crypt(true, a, usable(key, a.name, 'encrypt'), bytes(data));
      });
    }
    decrypt(algorithm, key, data) {
      const args = arguments;
      return run(() => {
        needs(args, 3, 'decrypt');
        cryptoKey(key);
        view(data);
        const a = normalize('decrypt', algorithm);
        return crypt(false, a, usable(key, a.name, 'decrypt'), bytes(data));
      });
    }
    deriveBits(algorithm, baseKey, length) {
      const args = arguments;
      return run(() => {
        needs(args, 2, 'deriveBits');
        cryptoKey(baseKey, 'The base key');
        const n = length === undefined || length === null ? null : enforce(length, 32, 'length');
        const a = normalize('deriveBits', algorithm);
        return deriveBits(a, usable(baseKey, a.name, 'deriveBits'), n);
      });
    }
    deriveKey(algorithm, baseKey, derivedKeyType, extractable, keyUsages) {
      const args = arguments;
      return run(() => {
        needs(args, 5, 'deriveKey');
        cryptoKey(baseKey, 'The base key');
        const usages = usagesOf(keyUsages);
        const a = normalize('deriveBits', algorithm);
        const imported = normalize('importKey', derivedKeyType);
        const length = keyLength(normalize('getKeyLength', derivedKeyType));
        const s = usable(baseKey, a.name, 'deriveKey');
        const bits = u8(deriveBits(a, s, length));
        return importKey('raw', bits, imported, !!extractable, usages);
      });
    }
    wrapKey(format, key, wrappingKey, wrapAlgorithm) {
      const args = arguments;
      return run(() => {
        needs(args, 4, 'wrapKey');
        const f = formatOf(format);
        cryptoKey(key);
        cryptoKey(wrappingKey, 'The wrapping key');
        let a;
        try { a = normalize('wrapKey', wrapAlgorithm); } catch (e) { a = normalize('encrypt', wrapAlgorithm); }
        const s = usable(wrappingKey, a.name, 'wrapKey');
        const out = exportKey(f, key);
        const data = f === 'jwk' ? new g.TextEncoder().encode(JSON.stringify(out)) : u8(out);
        if (a.name === 'AES-KW') throw notSupported('AES-KW is not supported here.');
        return crypt(true, a, s, data);
      });
    }
    unwrapKey(format, wrappedKey, unwrappingKey, unwrapAlgorithm, unwrappedKeyAlgorithm, extractable, keyUsages) {
      const args = arguments;
      return run(() => {
        needs(args, 7, 'unwrapKey');
        const f = formatOf(format);
        view(wrappedKey, 'The wrapped key');
        cryptoKey(unwrappingKey, 'The unwrapping key');
        const usages = usagesOf(keyUsages);
        let a;
        try { a = normalize('unwrapKey', unwrapAlgorithm); } catch (e) { a = normalize('decrypt', unwrapAlgorithm); }
        const imported = normalize('importKey', unwrappedKeyAlgorithm);
        const s = usable(unwrappingKey, a.name, 'unwrapKey');
        if (a.name === 'AES-KW') throw notSupported('AES-KW is not supported here.');
        const plain = u8(crypt(false, a, s, bytes(wrappedKey)));
        let d = plain;
        if (f === 'jwk') {
          try { d = JSON.parse(new g.TextDecoder().decode(plain)); } catch (e) { throw dataError('The wrapped key is not a JWK.'); }
          if (d === null || typeof d !== 'object') throw dataError('The wrapped key is not a JWK.');
        }
        return importKey(f, d, imported, !!extractable, usages);
      });
    }
  }

  const subtle = new SubtleCrypto(SUBTLE);
  // `crypto` becomes a Crypto: its methods move to the prototype.
  class Crypto {
    constructor() { throw new TypeError('Illegal constructor'); }
    get subtle() {
      if (this !== g.crypto) throw new TypeError('Illegal invocation');
      return subtle;
    }
  }
  for (const k of ['getRandomValues', 'randomUUID']) {
    def(Crypto.prototype, k, { value: g.crypto[k], writable: true, enumerable: true, configurable: true });
    delete g.crypto[k];
  }
  Object.setPrototypeOf(g.crypto, Crypto.prototype);
  for (const [name, C] of [['Crypto', Crypto], ['CryptoKey', CryptoKey], ['SubtleCrypto', SubtleCrypto]]) {
    def(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    for (const k of Object.getOwnPropertyNames(C.prototype)) {
      if (k !== 'constructor') def(C.prototype, k, Object.assign(Object.getOwnPropertyDescriptor(C.prototype, k), { enumerable: true }));
    }
    def(C, 'length', { value: 0 });
    def(g, name, { value: C, writable: true, configurable: true });
  }
  for (const [k, n] of Object.entries({ digest: 2, generateKey: 3, importKey: 5, exportKey: 2, sign: 3, verify: 4, encrypt: 3, decrypt: 3, deriveBits: 2, deriveKey: 5, wrapKey: 4, unwrapKey: 7 })) {
    def(SubtleCrypto.prototype[k], 'length', { value: n });
  }
});
