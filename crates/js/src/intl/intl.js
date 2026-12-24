// E154-M2: `Intl` and the `toLocale…` methods, evaluated when a script first uses one. The words and
// patterns are the files next to this one (E172-M1: 40 languages), made of CLDR's data by
// `tools/intl/locales.py`. `n` holds `load(locale)` (a file's text), `zone()` (the system's time zone),
// `offset(zone, ms)` (`[seconds east, abbreviation]`, or null for an unknown zone) and
// `compare(a, b, strength, numeric, upperFirst, ignorePunctuation, language)`.
// shortcut: Gregorian calendar only (and the Buddhist one in Thai), other languages as en
// (`resolvedOptions` says so), Serbian in Cyrillic only, words of Chinese and Japanese by script; the feature `intl` has all of ICU4X.
(function (n, language) {
  'use strict';
  const { defineProperty, assign, create } = Object;
  const range = (message) => new RangeError(message);

  // --- locales ---
  const TAG = /^([a-z]{2,3}|[a-z]{5,8})(?:-([a-z]{4}))?(?:-([a-z]{2}|\d{3}))?((?:-(?:[a-z\d]{5,8}|\d[a-z\d]{3}))*)((?:-[a-wy-z\d](?:-[a-z\d]{2,8})+)*)(?:-x(?:-[a-z\d]{1,8})+)?$/i;
  const OLD = { iw: 'he', in: 'id', ji: 'yi', mo: 'ro' };
  const title = (s) => s[0].toUpperCase() + s.slice(1).toLowerCase();
  const parse = (tag) => {
    const m = TAG.exec(tag);
    if (!m) throw range('Incorrect locale information provided');
    const l = m[1].toLowerCase(), keys = {};
    const u = /-u((?:-[a-z\d]{2,8})+)/i.exec(m[5] || '');
    let key = null;
    for (const part of u ? u[1].toLowerCase().slice(1).split('-') : []) {
      if (part.length === 2) keys[key = part] = keys[part] || ''; else if (key) keys[key] += (keys[key] && '-') + part;
    }
    return { language: OLD[l] || l, script: m[2] && title(m[2]), region: m[3] && m[3].toUpperCase(), variants: (m[4] || '').toLowerCase(), keys };
  };
  const base = (p) => p.language + (p.script ? '-' + p.script : '') + (p.region ? '-' + p.region : '') + p.variants;
  const full = (p) => {
    const keys = Object.keys(p.keys).sort().map((k) => '-' + k + (p.keys[k] && p.keys[k] !== 'true' ? '-' + p.keys[k] : ''));
    return base(p) + (keys.length ? '-u' + keys.join('') : '');
  };
  const canonical = (locales) => {
    if (locales === undefined) return [];
    if (locales === null) throw new TypeError('Cannot convert null to an object');
    const list = typeof locales === 'string' || locales instanceof Locale ? [locales] : Array.from(Object(locales));
    const out = [];
    for (const l of list) {
      if (typeof l !== 'string' && (typeof l !== 'object' || l === null)) throw new TypeError('Incorrect locale information provided');
      const tag = full(parse(String(l)));
      if (!out.includes(tag)) out.push(tag);
    }
    return out;
  };
  const DATA = create(null);
  const merged = (a, b) => {
    const out = { ...a };
    for (const k in b) out[k] = a && a[k] && b[k] && !Array.isArray(b[k]) && typeof b[k] === 'object' ? merged(a[k], b[k]) : b[k];
    return out;
  };
  // What the file `name` says; undefined when there is none.
  const file = (name) => {
    if (!(name in DATA)) {
      const text = n.load(name), own = text && JSON.parse(text);
      DATA[name] = own && (own.parent ? merged(file(own.parent), own) : own);
    }
    return DATA[name];
  };
  const SAME = { no: 'nb', tl: 'fil' };
  const tongue = (p) => SAME[p.language] || p.language;
  const data = (p) => {
    const l = tongue(p), r = p.region;
    if (l === 'zh') return file(p.script === 'Hans' ? l : /^(HK|MO)$/.test(r) ? 'zh-HK' : p.script === 'Hant' || r === 'TW' ? 'zh-TW' : l);
    const own = r && file(l + '-' + r);
    if (own || !r) return own || file(l);
    if (l === 'en') return file(/^(PH|PR|GU|VI|AS|MP|UM|US)$/.test(r) ? l : 'en-GB');
    if (l === 'es') return file(/^(ES|GQ|PH|EA|IC)$/.test(r) ? l : 'es-419');
    return file(l === 'pt' && r !== 'BR' ? 'pt-PT' : l);
  };
  // The first of `locales` there is data for, with the data.
  const resolve = (locales) => {
    const list = canonical(locales).map(parse);
    const p = list.find((x) => file(tongue(x))) || parse(language);
    const known = file(tongue(p)) ? p : parse('en-US');
    return { locale: base(known), language: tongue(known), keys: known.keys, d: data(known) };
  };
  const supported = (locales) => canonical(locales).filter((l) => file(tongue(parse(l))));
  // --- digits: by numbering system, the first ---
  const ZERO = { arab: 0x660, arabext: 0x6f0, beng: 0x9e6, deva: 0x966, fullwide: 0xff10, guru: 0xa66, gujr: 0xae6, khmr: 0x17e0, knda: 0xce6, laoo: 0xed0, mlym: 0xd66, mymr: 0x1040, orya: 0xb66, tamldec: 0xbe6, telu: 0xc66, thai: 0xe50, tibt: 0xf20 };
  const numbering = (o, s) => {
    const own = s.d.N ? Object.keys(ZERO).find((k) => ZERO[k] === s.d.N.codePointAt(0)) : 'latn';
    const known = (k) => (k === 'latn' || k === 'native' || k in ZERO ? k : undefined);
    const asked = known(pick(o, 'numberingSystem')) || known(s.keys.nu) || own;
    s.numberingSystem = asked === 'native' ? own : asked;
    if (own !== 'latn' && s.numberingSystem === 'latn') {
      const { g, d, m, pl } = file(s.d.parent).n;
      s.d = { ...s.d, n: { ...s.d.n, g, d, m, pl } };
    }
  };
  const said = (s, parts) => {
    const zero = ZERO[s.numberingSystem];
    return zero ? parts.map((p) => (p.type === 'literal' ? p : { ...p, value: p.value.replace(/\d/g, (c) => String.fromCharCode(zero + +c)) })) : parts;
  };

  // --- options ---
  const options = (o) => {
    if (o === null) throw new TypeError('Cannot convert null to an object');
    return o === undefined ? create(null) : Object(o);
  };
  const pick = (o, k, values, otherwise) => {
    let v = o[k];
    if (v === undefined) return otherwise;
    v = String(v);
    if (values && !values.includes(v)) throw range(`Value ${v} out of range for Intl options property ${k}`);
    return v;
  };
  const count = (o, k, low, high, otherwise) => {
    if (o[k] === undefined) return otherwise;
    const v = Number(o[k]);
    if (!(v >= low && v <= high)) throw range(`${k} value is out of range.`);
    return Math.floor(v);
  };
  const flag = (o, k, otherwise) => (o[k] === undefined ? otherwise : !!o[k]);
  const W = ['long', 'short', 'narrow'];
  const PRIVATE = new WeakMap();
  const of = (self, kind) => {
    const s = PRIVATE.get(self);
    if (!s || s.kind !== kind) throw new TypeError(`Method Intl.${kind.name} called on incompatible receiver ${typeof self}`);
    return s;
  };
  const join = (parts) => parts.map((p) => p.value).join('');
  // `text` split at the matches of `re`: `[literal, match, literal, …]`.
  const split = (text, re) => text.split(re);

  // --- decimals: the digits of a number as it is written, rounded exactly ---
  const decimal = (v) => {
    let s = typeof v === 'number' ? (Object.is(v, -0) ? '-0' : String(v)) : String(v);
    const negative = s[0] === '-';
    s = s.replace(/^[-+]/, '');
    const [, whole, fraction = '', e = 0] = /^(\d*)\.?(\d*)(?:e([-+]?\d+))?$/i.exec(s);
    let digits = whole + fraction, point = whole.length + Number(e);
    const zeros = /^0*/.exec(digits)[0].length;
    digits = digits.slice(zeros).replace(/0+$/, '');
    point = digits ? point - zeros : 0;
    return { negative, digits, point }; // 0.digits × 10^point
  };
  // `x` with at most `places` digits after the point (or before it, when negative).
  const round = (x, places, mode) => {
    const keep = x.point + places;
    if (keep >= x.digits.length) return x;
    const kept = keep > 0 ? x.digits.slice(0, keep) : '', rest = keep >= 0 ? x.digits.slice(keep) : '0' + x.digits;
    const half = rest[0] > '5' || (rest[0] === '5' && rest.length > 1) ? 1 : rest[0] === '5' ? 0 : -1;
    const odd = Number(kept.slice(-1) || 0) % 2 === 1;
    const up = { ceil: !x.negative, floor: x.negative, expand: true, trunc: false }[mode] ?? (half > 0 || (half === 0 && {
      halfExpand: true, halfTrunc: false, halfEven: odd, halfCeil: !x.negative, halfFloor: x.negative }[mode]));
    if (!up) return { ...x, digits: kept.replace(/0+$/, ''), point: kept ? x.point : 0 };
    if (!kept) return { ...x, digits: '1', point: 1 - places };
    const more = String(BigInt(kept) + 1n);
    return { ...x, digits: more.replace(/0+$/, ''), point: x.point + more.length - kept.length };
  };
  const written = (x, least) => { // [whole, fraction], at least `least` digits in the fraction
    const { digits, point } = x;
    const whole = point > 0 ? digits.slice(0, point).padEnd(point, '0') : '0';
    const fraction = point >= 0 ? digits.slice(point) : '0'.repeat(-point) + digits;
    return [whole, fraction.padEnd(least, '0')];
  };

  // --- plurals ---
  // The CLDR category of a number written `whole.fraction`.
  const plural = (s, [whole, fraction], ordinal) => {
    const w = +whole, a = w % 10, b = w % 100, plain = !fraction, zero = !/[1-9]/.test(fraction);
    const within = (x, low, high) => x >= low && x <= high;
    const teen = within(b, 11, 14), millions = plain && /[1-9]\d*0{6}$/.test(whole);
    if (ordinal) {
      if (!zero) return 'other';
      switch (s.language) {
        case 'en': return a === 1 && b !== 11 ? 'one' : a === 2 && b !== 12 ? 'two' : a === 3 && b !== 13 ? 'few' : 'other';
        case 'fr': case 'ms': case 'vi': case 'ro': case 'fil': return w === 1 ? 'one' : 'other';
        case 'it': return [8, 11, 80, 800].includes(w) ? 'many' : 'other';
        case 'sv': return within(a, 1, 2) && !within(b, 11, 12) ? 'one' : 'other';
        case 'uk': return a === 3 && b !== 13 ? 'few' : 'other';
        case 'hu': return w === 1 || w === 5 ? 'one' : 'other';
        case 'ca': return w === 1 || w === 3 ? 'one' : w === 2 ? 'two' : w === 4 ? 'few' : 'other';
        case 'hi': return w === 1 ? 'one' : w === 2 || w === 3 ? 'two' : w === 4 ? 'few' : w === 6 ? 'many' : 'other';
        case 'bn': return [1, 5, 7, 8, 9, 10].includes(w) ? 'one' : w === 2 || w === 3 ? 'two' : w === 4 ? 'few' : w === 6 ? 'many' : 'other';
        default: return 'other';
      }
    }
    const slavic = () => (a === 1 && b !== 11 ? 'one' : within(a, 2, 4) && !teen ? 'few' : 'many');
    switch (s.language) {
      case 'en': case 'de': case 'nl': case 'sv': case 'fi': case 'et': return w === 1 && plain ? 'one' : 'other';
      case 'it': case 'ca': return w === 1 && plain ? 'one' : millions ? 'many' : 'other';
      case 'pt': return (s.d.L ? w === 1 && plain : w < 2) ? 'one' : millions ? 'many' : 'other';
      case 'fr': return w < 2 ? 'one' : millions ? 'many' : 'other';
      case 'es': return w === 1 && zero ? 'one' : millions ? 'many' : 'other';
      case 'tr': case 'nb': case 'hu': case 'bg': case 'el': return w === 1 && zero ? 'one' : 'other';
      case 'da': return (w === 1 && zero) || (w < 2 && !zero) ? 'one' : 'other';
      case 'hi': case 'bn': return w === 0 || (w === 1 && zero) ? 'one' : 'other';
      case 'ru': case 'uk': return plain ? slavic() : 'other';
      case 'pl': return !plain ? 'other' : w === 1 ? 'one' : a === 1 ? 'many' : slavic();
      case 'cs': case 'sk': return !plain ? 'many' : w === 1 ? 'one' : within(w, 2, 4) ? 'few' : 'other';
      case 'ro': return w === 1 && plain ? 'one' : !plain || w === 0 || within(b, 1, 19) ? 'few' : 'other';
      case 'hr': case 'sr': {
        const x = plain ? w : +fraction, tens = x % 100;
        return x % 10 === 1 && tens !== 11 ? 'one' : within(x % 10, 2, 4) && !within(tens, 12, 14) ? 'few' : 'other';
      }
      case 'sl': return !plain ? 'few' : b === 1 ? 'one' : b === 2 ? 'two' : within(b, 3, 4) ? 'few' : 'other';
      case 'lt': return !zero ? 'many' : a === 1 && b !== 11 ? 'one' : a > 1 && !within(b, 11, 19) ? 'few' : 'other';
      case 'lv': {
        const f = +fraction, tens = f % 100;
        if ((zero && (a === 0 || within(b, 11, 19))) || (fraction.length === 2 && within(tens, 11, 19))) return 'zero';
        return (zero && a === 1) || (fraction.length === 2 ? f % 10 === 1 && tens !== 11 : f % 10 === 1) ? 'one' : 'other';
      }
      case 'ar': return !zero ? 'other' : w < 3 ? ['zero', 'one', 'two'][w] : within(b, 3, 10) ? 'few' : b > 10 ? 'many' : 'other';
      case 'he': return (w === 1 && plain) || (w === 0 && !plain) ? 'one' : w === 2 && plain ? 'two' : 'other';
      case 'fil': return [4, 6, 9].includes(plain ? a : fraction % 10) ? 'other' : 'one';
      default: return 'other';
    }
  };
  // The form of `list`, by `d.P`, that a number written `form` takes.
  const formed = (s, list, form) => list[Math.min(list.length - 1, s.d.P[0].indexOf(plural(s, form)))];

  // --- NumberFormat ---
  const DIGITS = { BIF: 0, CLP: 0, DJF: 0, GNF: 0, ISK: 0, JPY: 0, KMF: 0, KRW: 0, PYG: 0, RWF: 0, UGX: 0, VND: 0, VUV: 0, XAF: 0, XOF: 0, XPF: 0, BHD: 3, IQD: 3, JOD: 3, KWD: 3, LYD: 3, OMR: 3, TND: 3 };
  const MODES = ['ceil', 'floor', 'expand', 'trunc', 'halfCeil', 'halfFloor', 'halfExpand', 'halfTrunc', 'halfEven'];
  const digitOptions = (o, s, least, most) => {
    s.minimumIntegerDigits = count(o, 'minimumIntegerDigits', 1, 21, 1);
    let a = o.minimumFractionDigits, b = o.maximumFractionDigits;
    s.priority = pick(o, 'roundingPriority', ['auto', 'morePrecision', 'lessPrecision'], 'auto');
    s.roundingMode = pick(o, 'roundingMode', MODES, 'halfExpand');
    s.trailingZeroDisplay = pick(o, 'trailingZeroDisplay', ['auto', 'stripIfInteger'], 'auto');
    const significant = o.minimumSignificantDigits !== undefined || o.maximumSignificantDigits !== undefined;
    if (significant) {
      s.minimumSignificantDigits = count(o, 'minimumSignificantDigits', 1, 21, 1);
      s.maximumSignificantDigits = count(o, 'maximumSignificantDigits', s.minimumSignificantDigits, 21, 21);
      if (s.priority === 'auto') return;
    }
    if (a === undefined && b === undefined && s.notation === 'compact' && !significant) {
      s.compactDigits = true;
      return;
    }
    a = count(o, 'minimumFractionDigits', 0, 100, undefined);
    b = count(o, 'maximumFractionDigits', 0, 100, undefined);
    if (a !== undefined && b !== undefined && a > b) throw range('maximumFractionDigits value is out of range.');
    s.minimumFractionDigits = a ?? Math.min(least, b ?? least);
    s.maximumFractionDigits = b ?? Math.max(most, s.minimumFractionDigits);
  };
  const rounded = (s, x) => { // [the rounded decimal, digits its fraction has at least]
    if (s.compactDigits) return [round(x, Math.max(0, 2 - Math.max(x.point, x.digits ? -99 : 1)), s.roundingMode), 0];
    const bySignificant = () => {
      const r = round(x, s.maximumSignificantDigits - x.point, s.roundingMode);
      return [r, Math.max(0, s.minimumSignificantDigits - (r.digits ? r.point : 1))];
    };
    const byFraction = () => [round(x, s.maximumFractionDigits, s.roundingMode), s.minimumFractionDigits];
    if (s.maximumSignificantDigits === undefined) return byFraction();
    if (s.maximumFractionDigits === undefined) return bySignificant();
    const more = s.maximumSignificantDigits - x.point >= s.maximumFractionDigits;
    return more === (s.priority === 'morePrecision') ? bySignificant() : byFraction();
  };
  const grouped = (s, whole) => {
    const { g, cg, g4, g2 } = s.d.n, mark = (s.style === 'currency' && cg) || g;
    const from = s.useGrouping === 'min2' ? 5 : s.useGrouping === 'always' ? 4 : 3 + g4;
    if (!s.useGrouping || whole.length < from) return [{ type: 'integer', value: whole }];
    const out = [];
    for (let i = whole.length, k = 3; i > 0; i -= k, k = g2 ? 2 : 3) out.unshift({ type: 'integer', value: whole.slice(Math.max(0, i - k), i) }, { type: 'group', value: mark });
    return out.slice(0, -1);
  };
  const numeric = (v) => {
    if (typeof v === 'object' && v !== null) v = v[Symbol.toPrimitive] ? v[Symbol.toPrimitive]('number') : v.valueOf();
    if (typeof v === 'bigint') return v;
    if (typeof v === 'string' && /^\s*[-+]?(\d+\.?\d*|\.\d+)(e[-+]?\d{1,3})?\s*$/i.test(v)) return v.trim();
    return Number(v);
  };
  const literal = (value, type = 'literal') => ({ type, value });
  // The words around a number in `pattern`, `#` being the number, as parts of `type`.
  const around = (pattern, body, type) => split(pattern, /(#)/).flatMap((t) => (t === '#' ? body
    : split(t, /(^[\s\u00a0\u202f]+|[\s\u00a0\u202f]+$)/).filter(Boolean).map((w) => literal(w, /^[\s\u00a0\u202f]+$/.test(w) ? 'literal' : type))));
  const numberParts = (s, v) => said(s, latinParts(s, v));
  const latinParts = (s, v) => {
    const { d } = s;
    v = numeric(v);
    const special = typeof v === 'number' && !Number.isFinite(v);
    let negative, body, form = ['0', ''];
    if (special) {
      negative = v < 0;
      body = [Number.isNaN(v) ? literal(d.n.N, 'nan') : literal(d.n.i, 'infinity')];
    } else {
      const x = decimal(v);
      negative = x.negative;
      if (s.style === 'percent' && x.digits) x.point += 2;
      let exponent = 0, pattern = null, r;
      if (s.notation !== 'standard' && x.digits) {
        const scale = (m) => {
          if (s.notation === 'scientific') return m;
          if (s.notation === 'engineering') return Math.floor(m / 3) * 3;
          if (m < 3) return 0;
          pattern = d.k[s.style === 'currency' ? 'short' : s.compactDisplay][Math.min(m, 14) - 3];
          return Math.min(m, 14) - pattern[0] + 1;
        };
        const at = (m) => { pattern = null; exponent = scale(m); return rounded(s, { ...x, point: x.point - exponent }); };
        r = at(x.point - 1);
        const m = r[0].point + exponent - 1;
        if (r[0].digits && m > x.point - 1) r = at(m);
      } else r = rounded(s, x);
      form = written(...r);
      if (s.trailingZeroDisplay === 'stripIfInteger' && !/[1-9]/.test(form[1])) form[1] = '';
      if (!/[1-9]/.test(form.join(''))) negative = negative && s.signDisplay !== 'negative' && s.signDisplay !== 'exceptZero' ? negative : false;
      const whole = form[0].padStart(s.minimumIntegerDigits, '0');
      body = grouped(s, whole);
      if (form[1]) body.push({ type: 'decimal', value: (s.style === 'currency' && d.n.cd) || d.n.d }, { type: 'fraction', value: form[1] });
      if (s.notation === 'scientific' || s.notation === 'engineering') {
        body.push(literal(d.n.e[0], 'exponentSeparator'));
        if (exponent < 0) body.push(literal(d.n.e[1], 'exponentMinusSign'));
        body.push(literal(String(Math.abs(exponent)), 'exponentInteger'));
      } else if (pattern) {
        const word = (form.join('') === '1' && pattern[2]) || formed(s, pattern[1], form);
        if (!word.includes('#')) body = around('#' + word.replace('#', ''), body, 'compact').filter((p) => p.type !== 'integer');
        else if (word !== '#') body = around(word, body, 'compact');
      }
    }
    const zero = !special && !/[1-9]/.test(form.join(''));
    const nan = special && Number.isNaN(v);
    let sign = negative ? '-' : '';
    if (s.signDisplay === 'never') sign = '';
    else if (!negative && (s.signDisplay === 'always' || (s.signDisplay === 'exceptZero' && !zero && !nan))) sign = '+';
    const signed = sign && literal(sign === '-' ? d.n.m : d.n.pl, sign === '-' ? 'minusSign' : 'plusSign');
    if (s.style === 'percent') body = around(d.n.p, body, s.percent);
    if (s.style === 'unit') {
      let words = d.u[s.unit];
      if (!words) {
        const [a, b] = s.unit.split('-per-');
        words = b && d.u[a].map((w, i) => w.map((t) => t + d.u[b][i].at(0).replace(/^#[\s\u00a0\u202f]*/, '/')));
      }
      body = around(formed(s, words[['short', 'long', 'narrow'].indexOf(s.unitDisplay)], form), body, 'unit');
    }
    if (s.style !== 'currency') return signed ? [signed, ...body] : body;
    const [symbol, narrow, , ...names] = d.c[s.currency] || Array(4).fill(s.currency);
    if (s.currencyDisplay === 'name') {
      const out = around(d.cn.replace('¤', formed(s, names, form)), body, 'currency');
      return signed ? [signed, ...out] : out;
    }
    const text = { symbol, narrowSymbol: narrow, code: s.currency }[s.currencyDisplay];
    const form1 = d.n.c[sign === '-' && s.currencySign === 'accounting' ? 2 : sign ? 1 : 0];
    const letters = [/^\p{L}/u, /\p{L}$/u].map((re) => re.test(text));
    const out = split(form1, /([#¤()-])/).filter(Boolean).flatMap((t) => {
      if (t === '#') return body;
      if (t === '-') return [signed];
      if (t !== '¤') return [literal(t)];
      const before = letters[0] && form1.includes('#¤'), after = letters[1] && form1.includes('¤#');
      return [before && literal('\u00a0'), literal(text, 'currency'), after && literal('\u00a0')].filter(Boolean);
    });
    return out;
  };
  class NumberFormat {
    constructor(locales, o) {
      const s = assign(resolve(locales), { kind: NumberFormat });
      o = options(o);
      numbering(o, s);
      s.style = pick(o, 'style', ['decimal', 'percent', 'currency', 'unit'], 'decimal');
      const currency = pick(o, 'currency'), unit = pick(o, 'unit');
      if (currency !== undefined && !/^[a-z]{3}$/i.test(currency)) throw range(`Invalid currency code : ${currency}`);
      if (unit !== undefined && !unit.split('-per-').every((u, i, all) => all.length <= 2 && data(parse('en')).u[u])) throw range(`Invalid unit argument for Intl.NumberFormat() '${unit}'`);
      if (s.style === 'currency') {
        if (currency === undefined) throw new TypeError('Currency code is required with currency style.');
        s.currency = currency.toUpperCase();
        s.currencyDisplay = pick(o, 'currencyDisplay', ['code', 'symbol', 'narrowSymbol', 'name'], 'symbol');
        s.currencySign = pick(o, 'currencySign', ['standard', 'accounting'], 'standard');
      }
      if (s.style === 'unit') {
        if (unit === undefined) throw new TypeError('Required option "unit" must not be undefined');
        s.unit = unit;
        s.unitDisplay = pick(o, 'unitDisplay', W, 'short');
      }
      s.notation = pick(o, 'notation', ['standard', 'scientific', 'engineering', 'compact'], 'standard');
      const own = s.style === 'currency' && s.notation === 'standard' ? DIGITS[s.currency] ?? 2 : 0;
      digitOptions(o, s, own, s.style === 'currency' && s.notation === 'standard' ? own : s.style === 'percent' ? 0 : 3);
      if (s.notation === 'compact') s.compactDisplay = pick(o, 'compactDisplay', ['short', 'long'], 'short');
      s.percent = s.notation === 'compact' ? 'unit' : 'percentSign';
      const grouping = o.useGrouping;
      s.useGrouping = grouping === undefined || grouping === 'true' || grouping === 'false' ? (s.notation === 'compact' ? 'min2' : 'auto')
        : grouping === true ? 'always' : !grouping ? false : pick(o, 'useGrouping', ['min2', 'auto', 'always']);
      s.signDisplay = pick(o, 'signDisplay', ['auto', 'never', 'always', 'exceptZero', 'negative'], 'auto');
      PRIVATE.set(this, s);
    }
    get format() {
      const s = of(this, NumberFormat);
      return s.bound || (s.bound = (v) => join(numberParts(s, v)));
    }
    formatToParts(v) { return numberParts(of(this, NumberFormat), v); }
    formatRange(a, b) {
      const s = of(this, NumberFormat);
      if (a === undefined || b === undefined) throw new TypeError('start or end is undefined');
      const [x, y] = [a, b].map((v) => join(numberParts(s, v)));
      return x === y ? '~' + x : `${x}${/^\d+$/.test(x + y) ? '–' : ' – '}${y}`;
    }
    resolvedOptions() {
      const s = of(this, NumberFormat), out = { locale: s.locale, numberingSystem: s.numberingSystem };
      for (const k of ['style', 'currency', 'currencyDisplay', 'currencySign', 'unit', 'unitDisplay']) if (s[k] !== undefined) out[k] = s[k];
      digitsOut(s, out);
      out.useGrouping = s.useGrouping;
      out.notation = s.notation;
      if (s.compactDisplay) out.compactDisplay = s.compactDisplay;
      out.signDisplay = s.signDisplay;
      return roundingOut(s, out);
    }
  }
  const digitsOut = (s, out) => {
    out.minimumIntegerDigits = s.minimumIntegerDigits;
    const all = s.compactDigits ? { minimumFractionDigits: 0, maximumFractionDigits: 0, minimumSignificantDigits: 1, maximumSignificantDigits: 2 } : s;
    for (const k of ['minimumFractionDigits', 'maximumFractionDigits', 'minimumSignificantDigits', 'maximumSignificantDigits']) if (all[k] !== undefined) out[k] = all[k];
  };
  const roundingOut = (s, out) => assign(out, { roundingIncrement: 1, roundingMode: s.roundingMode, roundingPriority: s.compactDigits ? 'morePrecision' : s.priority, trailingZeroDisplay: s.trailingZeroDisplay });

  class PluralRules {
    constructor(locales, o) {
      const s = assign(resolve(locales), { kind: PluralRules, notation: 'standard' });
      o = options(o);
      s.type = pick(o, 'type', ['cardinal', 'ordinal'], 'cardinal');
      digitOptions(o, s, 0, 3);
      PRIVATE.set(this, s);
    }
    select(v) {
      const s = of(this, PluralRules);
      v = Number(v);
      if (!Number.isFinite(v)) return 'other';
      return plural(s, written(...rounded(s, decimal(v))), s.type === 'ordinal');
    }
    selectRange(a, b) { this.select(a); return this.select(b); }
    resolvedOptions() {
      const s = of(this, PluralRules), out = { locale: s.locale, type: s.type, notation: 'standard' };
      digitsOut(s, out);
      out.pluralCategories = [...s.d.P[s.type === 'ordinal' ? 1 : 0]];
      return roundingOut(s, out);
    }
  }

  // --- DateTimeFormat ---
  const FORMS = { weekday: W, era: W, year: ['2-digit', 'numeric'], month: ['2-digit', 'numeric', ...W], day: ['2-digit', 'numeric'],
    dayPeriod: W, hour: ['2-digit', 'numeric'], minute: ['2-digit', 'numeric'], second: ['2-digit', 'numeric'] };
  const zoneOf = (name) => {
    const m = /^([-+])(\d\d):?(\d\d)?$/.exec(name);
    if (m && m[2] < 24 && !(m[3] > 59)) return `${m[1]}${m[2]}:${m[3] || '00'}`;
    if (/^(utc|gmt|etc\/(utc|gmt|uct|zulu|universal|greenwich))$/i.test(name)) return 'UTC';
    const cased = [name, name.toLowerCase().replace(/(^|[/_-])([a-z])/g, (_, a, b) => a + b.toUpperCase()).replace(/_(Of|Au|Es)_/g, (x) => x.toLowerCase())];
    const found = cased.find((z) => n.offset(z, 0));
    if (!found) throw range(`Invalid time zone specified: ${name}`);
    return found;
  };
  const offset = (zone, ms) => {
    if (zone === 'UTC') return [0, 'UTC'];
    const m = /^([-+])(\d\d):(\d\d)$/.exec(zone);
    return m ? [(m[1] === '-' ? -60 : 60) * (m[2] * 60 + +m[3]), ''] : n.offset(zone, ms);
  };
  // Hours east, for the abbreviations that more than one zone has.
  const EAST = { CST: -6, IST: 5.5, BST: 1, PST: -8 };
  const zoneText = (s, ms) => {
    const [seconds, name] = offset(s.timeZone, ms), long = s.timeZoneName.startsWith('long'), { tz } = s.d;
    const key = name === 'CST' && seconds === 28800 ? 'CST8' : name;
    const known = tz[key], at = (h) => key in EAST && EAST[key] !== h;
    if (known && (ms >= 0 || key === 'UTC') && !s.timeZoneName.endsWith('Offset') && !at(seconds / 3600)) {
      return known[long ? 1 : 0];
    }
    const utc = tz.KST[0].split('+')[0], minutes = Math.abs(Math.trunc(seconds / 60)), h = Math.trunc(minutes / 60), m = minutes % 60;
    if (!minutes) return utc;
    const sign = seconds < 0 ? (/[-\u2212](?=5$)/.exec(tz.EST[0]) || '-')[0] : '+';
    return long ? `${utc}${sign}${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}` : `${utc}${sign}${h}${m ? ':' + String(m).padStart(2, '0') : ''}`;
  };
  const timeKey = (s) => (s.hour ? 'h' + (s.minute || s.second ? 'm' : '') : s.minute ? 'm' : '') + (s.second ? 's' : '');
  const pattern = (s) => {
    const { d } = s, half = s.hourCycle === 'h12' || s.hourCycle === 'h11';
    const T = (key) => d.t[(half ? 'a' : '') + key];
    if (s.dateStyle || s.timeStyle) {
      const i = (x) => ['full', 'long', 'medium', 'short'].indexOf(x);
      const day = s.dateStyle && d.D[i(s.dateStyle)];
      if (!s.timeStyle) return day;
      let time = d.T[i(s.timeStyle)];
      if (half !== /\{a\}/.test(time)) {
        time = T(s.timeStyle === 'short' ? 'hm' : 'hms');
        if (/\{hh\}/.test(d.T[i(s.timeStyle)])) time = time.replace('{h}', '{hh}');
        if (i(s.timeStyle) < 2) time = d.z.replace('#', () => time);
      }
      return day ? d.J[i(s.dateStyle)].replace(/[#@]/g, (c) => (c === '#' ? day : time)) : time;
    }
    const month = { numeric: 'M', '2-digit': 'M', short: 'MMM', long: 'MMMM', narrow: 'MMM' }[s.month] || '';
    const week = s.weekday ? (s.weekday === 'long' ? 'EEEE' : 'E') : '';
    const key = week + (s.year || s.era ? 'y' : '') + month + (s.day ? 'd' : '');
    let day = key && d.d[key];
    if (key === 'yd' && s.year === '2-digit' && s.day === 'numeric') day = day.replace(/\([^:]*: (.*)\)/, '$1');
    if (s.era) {
      const year = d.Gy.replace(/\{y\}/, () => '{y}');
      day = !month && !s.day && !week ? year : /\{y\}年?/.test(day) && /^(ko|ja|zh)$/.test(s.language)
        ? day.replace(/\{y\}/, s.language === 'ko' ? '{G} {y}' : '{G}{y}') : day + ' {G}';
    }
    let time = timeKey(s) && T(timeKey(s));
    if (time && s.timeZoneName) time = d.z.replace('#', () => time);
    else if (s.timeZoneName) day = d.dz.replace('#', () => day);
    if (!day || !time) return day || time;
    const how = key === 'E' ? 'E' : key === 'EEEE' ? 'EL' : key === 'd' ? 'd' : month !== 'MMMM' ? (s.month === 'narrow' ? 'M' : month || 'M') : week ? 'EEEE' : month;
    return (d.j[how] || d.j.M).replace(/[#@]/g, (c) => (c === '#' ? day : time));
  };
  const time = (v) => {
    const ms = v === undefined ? Date.now() : Number(v);
    if (!(Math.abs(ms) <= 8.64e15)) throw range('Invalid time value');
    return Math.trunc(ms);
  };
  const dateParts = (s, ms) => said(s, latinDate(s, ms));
  const latinDate = (s, ms) => {
    const at = new Date(ms + offset(s.timeZone, ms)[0] * 1000), { d } = s;
    const year = at.getUTCFullYear() + (s.calendar === 'buddhist' ? 543 : 0), month = at.getUTCMonth(), h = at.getUTCHours();
    const two = (v, pad) => (pad ? String(v).padStart(2, '0') : String(v));
    const name = (table, i, width, at) => table[width][Math.min(at, table[width].length - 1)][i];
    const hour = { h11: h % 12, h12: h % 12 || 12, h23: h, h24: h || 24 }[s.hourCycle];
    // The widths of a pattern hold when none was asked for.
    const asked = s.month === '2-digit' || s.day === '2-digit';
    s.pattern ||= pattern(s);
    return split(s.pattern, /\{(\w+)\}/).flatMap((t, i) => {
      if (i % 2 === 0) return t ? [literal(t)] : [];
      const w = t.length > 1;
      switch (t) {
        case 'y': case 'yy': { const y = s.era && year < 1 ? 1 - year : year; return [literal(t === 'yy' || s.year === '2-digit' ? two(Math.abs(y) % 100, true) : String(y), 'year')]; }
        case 'M': case 'MM': return [literal(two(month + 1, asked ? s.month === '2-digit' : w), 'month')];
        case 'MMM': case 'MMMM': return [literal(name(d.M, month, s.month === 'narrow' ? 'narrow' : t === 'MMM' ? 'short' : 'long', s.day || s.dateStyle ? 0 : s.year ? 1 : 2), 'month')];
        case 'd': case 'dd': return [literal(two(at.getUTCDate(), asked ? s.day === '2-digit' : w), 'day')];
        case 'cccc': return [literal(d.E.long[1][at.getUTCDay()], 'weekday')];
        case 'E': case 'EEEE': return [literal(name(d.E, at.getUTCDay(), s.weekday === 'narrow' ? 'narrow' : w ? 'long' : 'short', s.day || s.dateStyle ? 0 : 1), 'weekday')];
        case 'h': case 'hh': return [literal(two(hour, s.hour === '2-digit' || (w && !(s.hour && s.minute === '2-digit'))), 'hour')];
        case 'm': case 'mm': return [literal(two(at.getUTCMinutes(), w), 'minute')];
        case 's': case 'ss': {
          const out = [literal(two(at.getUTCSeconds(), w), 'second')];
          if (s.fractionalSecondDigits) out.push(literal(d.n.d), literal(String(at.getUTCMilliseconds()).padStart(3, '0').slice(0, s.fractionalSecondDigits), 'fractionalSecond'));
          return out;
        }
        case 'a': return [literal(s.timeStyle && d.B ? d.B[h] : d.a[h < 12 ? 0 : 1], 'dayPeriod')];
        case 'G': return [literal(d.G[s.era || 'short'][year < 1 ? 0 : 1], 'era')];
        default: return [literal(zoneText(s, ms), 'timeZoneName')];
      }
    });
  };
  // `need` (date, time, any) and `add` (date, time, all): what is shown when nothing is asked for.
  const dateState = (locales, o, need, add) => {
    const s = assign(resolve(locales), { kind: DateTimeFormat });
    o = options(o);
    numbering(o, s);
    s.calendar = s.d.C === 'buddhist' && (pick(o, 'calendar') || s.keys.ca || s.d.C) === s.d.C ? s.d.C : 'gregory';
    const cycle = pick(o, 'hourCycle', ['h11', 'h12', 'h23', 'h24'], s.keys.hc);
    const zone = o.timeZone;
    s.timeZone = zone === undefined ? n.zone() : zoneOf(String(zone));
    for (const k in FORMS) s[k] = pick(o, k, FORMS[k]);
    s.fractionalSecondDigits = count(o, 'fractionalSecondDigits', 1, 3);
    s.timeZoneName = pick(o, 'timeZoneName', ['short', 'long', 'shortOffset', 'longOffset', 'shortGeneric', 'longGeneric']);
    const STYLES = ['full', 'long', 'medium', 'short'];
    s.dateStyle = pick(o, 'dateStyle', STYLES);
    s.timeStyle = pick(o, 'timeStyle', STYLES);
    const date = s.weekday || s.year || s.month || s.day, clock = s.dayPeriod || s.hour || s.minute || s.second || s.fractionalSecondDigits;
    if (s.dateStyle || s.timeStyle) {
      if (date || clock || s.era || s.timeZoneName) throw new TypeError(`Can't set option ${Object.keys(FORMS).find((k) => s[k]) || 'timeZoneName'} when ${s.dateStyle ? 'dateStyle' : 'timeStyle'} is used`);
      if ((need === 'date' && s.timeStyle) || (need === 'time' && s.dateStyle)) throw new TypeError(`Invalid option : ${need === 'date' ? 'timeStyle' : 'dateStyle'}`);
      if (s.timeStyle === 'full') s.timeZoneName = 'long'; else if (s.timeStyle === 'long') s.timeZoneName = 'short';
    } else if (!((need !== 'time' && date) || (need !== 'date' && clock))) {
      if (add !== 'time') s.year = s.month = s.day = 'numeric';
      if (add !== 'date') s.hour = s.minute = s.second = 'numeric';
    }
    if (s.fractionalSecondDigits && !s.second) s.second = 'numeric';
    if (s.dayPeriod && !s.hour) s.hour = 'numeric';
    if (s.hour || s.timeStyle) {
      const half = o.hour12;
      s.hourCycle = half !== undefined ? (half ? 'h12' : 'h23') : cycle || s.d.h;
    }
    return s;
  };
  class DateTimeFormat {
    constructor(locales, o) { PRIVATE.set(this, dateState(locales, o, 'any', 'date')); }
    get format() {
      const s = of(this, DateTimeFormat);
      return s.bound || (s.bound = (v) => join(dateParts(s, time(v))));
    }
    formatToParts(v) { return dateParts(of(this, DateTimeFormat), time(v)); }
    // shortcut: a month or year both ends share is written twice.
    formatRange(a, b) {
      let s = of(this, DateTimeFormat);
      if (a === undefined || b === undefined) throw new TypeError('startDate or endDate cannot be undefined');
      const ends = [a, b].map(time);
      const days = { ...s, pattern: '{y}/{M}/{d}', era: undefined, year: 'numeric', month: 'numeric', day: 'numeric' };
      const [from, to] = ends.map((ms) => join(dateParts(days, ms)).split('/'));
      const date = s.weekday || s.year || s.month || s.day, one = String(from) === String(to);
      // The ends say what tells them apart.
      if (!s.dateStyle && !one && (!date || (from[0] !== to[0] && !s.year && s.month))) {
        s = { ...s, ...(s.timeStyle && { timeStyle: undefined, hour: 'numeric', minute: 'numeric', second: s.timeStyle === 'short' ? undefined : 'numeric' }), pattern: undefined, year: 'numeric', month: s.month || 'numeric', day: s.day || (date ? undefined : 'numeric') };
      }
      const [x, y] = ends.map((ms) => dateParts(s, ms));
      if (join(x) === join(y)) return join(x);
      const i = y.findIndex((p) => ['hour', 'minute', 'second', 'dayPeriod'].includes(p.type));
      const text = join(x), wide = !one && ((s.language === 'ko' && (i >= 0 || /\.$/.test(text))) ? ' ~ ' : i >= 0 && s.d.B ? ' – ' : null);
      const mark = wide || s.d.R[i >= 0 && one ? 1 : 0];
      return text + mark + join(i >= 0 && one ? y.slice(i) : y);
    }
    formatRangeToParts(a, b) { return [{ type: 'literal', value: this.formatRange(a, b), source: 'shared' }]; }
    resolvedOptions() {
      const s = of(this, DateTimeFormat), out = { locale: s.locale, calendar: s.calendar, numberingSystem: s.numberingSystem, timeZone: s.timeZone };
      if (s.hourCycle) { out.hourCycle = s.hourCycle; out.hour12 = s.hourCycle === 'h11' || s.hourCycle === 'h12'; }
      if (s.dateStyle || s.timeStyle) {
        for (const k of ['dateStyle', 'timeStyle']) if (s[k]) out[k] = s[k];
        return out;
      }
      s.pattern ||= pattern(s);
      const pads = { year: 'yy', month: 'MM', day: 'dd', hour: 'hh', minute: 'mm', second: 'ss' };
      for (const k of [...Object.keys(FORMS), 'fractionalSecondDigits', 'timeZoneName']) {
        if (!s[k]) continue;
        out[k] = s[k] === 'numeric' && s.pattern.includes(`{${pads[k]}}`) ? '2-digit' : k === 'month' && s[k] !== '2-digit' && s.pattern.includes('{M}') ? 'numeric' : s[k];
      }
      return out;
    }
  }

  // --- the rest ---
  const UNITS = ['second', 'minute', 'hour', 'day', 'week', 'month', 'quarter', 'year'];
  const relativeParts = (s, v, unit) => {
    unit = String(unit).replace(/s$/, '');
    if (!UNITS.includes(unit)) throw range(`Invalid unit argument for format() '${unit}'`);
    v = Number(v);
    if (!Number.isFinite(v)) throw range('Invalid value for format()');
    const table = s.d.r[unit][W.indexOf(s.style)], past = v < 0 || Object.is(v, -0);
    if (s.numeric === 'auto' && table[2][v] !== undefined) return [literal(table[2][v])];
    const body = numberParts(s.number, Math.abs(v)), form = written(...rounded(s.number, decimal(Math.abs(v))));
    return split(formed(s, table[past ? 0 : 1], form), /(#)/).filter(Boolean).flatMap((t) => (t === '#' ? body.map((p) => ({ ...p, unit })) : [literal(t)]));
  };
  class RelativeTimeFormat {
    constructor(locales, o) {
      const s = assign(resolve(locales), { kind: RelativeTimeFormat });
      o = options(o);
      s.style = pick(o, 'style', W, 'long');
      s.numeric = pick(o, 'numeric', ['always', 'auto'], 'always');
      s.number = PRIVATE.get(new NumberFormat(full({ ...parse(s.locale), keys: s.keys })));
      PRIVATE.set(this, s);
    }
    format(v, unit) { return join(relativeParts(of(this, RelativeTimeFormat), v, unit)); }
    formatToParts(v, unit) { return relativeParts(of(this, RelativeTimeFormat), v, unit); }
    resolvedOptions() {
      const s = of(this, RelativeTimeFormat);
      return { locale: s.locale, style: s.style, numeric: s.numeric, numberingSystem: s.number.numberingSystem };
    }
  }

  const listParts = (s, list) => {
    const items = [];
    if (list !== undefined) for (const x of list) { if (typeof x !== 'string') throw new TypeError('Iterable yielded a non-String value'); items.push(x); }
    const [two, start, middle, end] = s.d.l[s.type][W.indexOf(s.style)].concat('', '', '');
    return items.flatMap((x, i) => {
      const mark = i === 0 ? null : items.length === 2 ? two : i === items.length - 1 ? end : i === 1 ? start : middle;
      // Spanish: y before i, o before o.
      const said = s.language !== 'es' || !mark ? mark : mark === ' y ' && /^h?i(?!a|e)/i.test(x) ? ' e ' : mark === ' o ' && /^(h?o|8)/i.test(x) ? ' u ' : mark;
      return said ? [literal(said), literal(x, 'element')] : [literal(x, 'element')];
    });
  };
  class ListFormat {
    constructor(locales, o) {
      const s = assign(resolve(locales), { kind: ListFormat });
      o = options(o);
      s.type = pick(o, 'type', ['conjunction', 'disjunction', 'unit'], 'conjunction');
      s.style = pick(o, 'style', W, 'long');
      PRIVATE.set(this, s);
    }
    format(list) { return join(listParts(of(this, ListFormat), list)); }
    formatToParts(list) { return listParts(of(this, ListFormat), list); }
    resolvedOptions() { const s = of(this, ListFormat); return { locale: s.locale, type: s.type, style: s.style }; }
  }

  const collate = (s, a, b) => n.compare(String(a).normalize('NFD'), String(b).normalize('NFD'), ['base', 'accent', 'case', 'variant'].indexOf(s.sensitivity), s.numeric, s.caseFirst === 'upper', s.ignorePunctuation, s.language);
  class Collator {
    constructor(locales, o) {
      const s = assign(resolve(locales), { kind: Collator });
      o = options(o);
      s.usage = pick(o, 'usage', ['sort', 'search'], 'sort');
      s.numeric = flag(o, 'numeric', 'kn' in s.keys && s.keys.kn !== 'false');
      s.caseFirst = pick(o, 'caseFirst', ['upper', 'lower', 'false'], s.keys.kf || 'false');
      s.sensitivity = pick(o, 'sensitivity', ['base', 'accent', 'case', 'variant'], 'variant');
      s.ignorePunctuation = flag(o, 'ignorePunctuation', false);
      PRIVATE.set(this, s);
    }
    get compare() {
      const s = of(this, Collator);
      return s.bound || (s.bound = (a, b) => collate(s, a, b));
    }
    resolvedOptions() {
      const s = of(this, Collator);
      return { locale: s.locale, usage: s.usage, sensitivity: s.sensitivity, ignorePunctuation: s.ignorePunctuation, collation: 'default', numeric: s.numeric, caseFirst: s.caseFirst };
    }
  }

  // Made when text is first segmented.
  let made;
  const patterns = () => made || (made = {
    GRAPHEME: /\r\n|\p{RI}\p{RI}|\p{Extended_Pictographic}(?:[\p{M}\p{EMod}\u200d\ufe0f]*\u200d\p{Extended_Pictographic})*[\p{M}\p{EMod}\u200d]*|[\u1100-\u115f]*(?:[\uac00-\ud7a3]|[\u1160-\u11a7]+)[\u1160-\u11ff]*[\p{M}\u200d]*|[^\r\n\p{Cc}][\p{M}\u200d\u200c]*|[^]/uy,
    WORD: /\r\n|[\p{L}\p{N}_](?:[\p{L}\p{N}\p{M}_]|['’.:·](?=\p{L})(?<=\p{L}.)|[.,;'](?=\p{N})(?<=\p{N}.))*|\p{Zs}+/uy,
    SCRIPT: /[\p{sc=Han}々]+|\p{sc=Hiragana}+|[\p{sc=Katakana}ー]+|(?:(?![\p{sc=Han}\p{sc=Hiragana}\p{sc=Katakana}々ー])[^])+/gu,
    SENTENCE: /(?:[^.!?。！？\n]|[.!?]+(?![.!?\s"'”’)]|$))*(?:[.!?]+(?=\s|$)["'”’)]*\s*|[。！？]+[」』”’)]*\s*|\n|[.!?]|$)/uy,
  });
  const pieces = (s, text) => {
    const { GRAPHEME, WORD, SCRIPT, SENTENCE } = patterns(), out = [], re = { grapheme: GRAPHEME, word: WORD, sentence: SENTENCE }[s.granularity];
    re.lastIndex = 0;
    for (let at = 0; at < text.length;) {
      re.lastIndex = GRAPHEME.lastIndex = at;
      const m = re.exec(text) || GRAPHEME.exec(text);
      at += m[0].length;
      for (const p of s.granularity === 'word' && /[\p{sc=Han}\p{sc=Hiragana}\p{sc=Katakana}]/u.test(m[0]) ? m[0].match(SCRIPT) : [m[0]]) out.push(p);
    }
    let index = 0;
    return out.map((segment) => {
      const p = { segment, index, input: text };
      if (s.granularity === 'word') p.isWordLike = /[\p{L}\p{N}]/u.test(segment);
      index += segment.length;
      return p;
    });
  };
  class Segments {
    containing(i = 0) {
      i = Math.trunc(Number(i)) || 0;
      return of(this, Segments).list().find((p) => i >= p.index && i < p.index + p.segment.length);
    }
    [Symbol.iterator]() { return of(this, Segments).list().map((p) => ({ ...p }))[Symbol.iterator](); }
  }
  class Segmenter {
    constructor(locales, o) {
      const s = assign(resolve(locales), { kind: Segmenter });
      s.granularity = pick(options(o), 'granularity', ['grapheme', 'word', 'sentence'], 'grapheme');
      PRIVATE.set(this, s);
    }
    segment(text) {
      const s = of(this, Segmenter), out = create(Segments.prototype);
      let list;
      text = String(text);
      PRIVATE.set(out, { kind: Segments, list: () => list || (list = pieces(s, text)) });
      return out;
    }
    resolvedOptions() { const s = of(this, Segmenter); return { locale: s.locale, granularity: s.granularity }; }
  }

  class DisplayNames {
    constructor(locales, o) {
      const s = assign(resolve(locales), { kind: DisplayNames });
      if (o === undefined) throw new TypeError('Cannot convert undefined to an object');
      s.style = pick(options(o), 'style', W, 'long');
      s.type = pick(o, 'type', ['language', 'region', 'script', 'currency', 'calendar', 'dateTimeField']);
      if (s.type === undefined) throw new TypeError('Required option "type" must not be undefined');
      s.fallback = pick(o, 'fallback', ['code', 'none'], 'code');
      PRIVATE.set(this, s);
    }
    of(code) {
      const s = of(this, DisplayNames), { d } = s;
      code = String(code);
      const bad = () => range('Invalid argument to Intl.DisplayNames.prototype.of');
      let name;
      if (s.type === 'language') {
        code = base(parse(code));
        const p = parse(code), of1 = d.nl[p.language];
        const more = [d.ns[p.script] || p.script, d.nr[p.region] || p.region].filter(Boolean);
        name = d.nl[code] || (of1 && (more.length ? (s.language === 'zh' ? of1 + '（' + more.join('，') + '）' : of1 + (s.language === 'ko' ? '(' : ' (') + more.join(', ') + ')') : of1));
      } else if (s.type === 'region') {
        if (!/^([a-z]{2}|\d{3})$/i.test(code)) throw bad();
        name = (s.style !== 'long' && d.rs[code.toUpperCase()]) || d.nr[code = code.toUpperCase()];
      } else if (s.type === 'script') {
        if (!/^[a-z]{4}$/i.test(code)) throw bad();
        name = d.ns[code = title(code)];
      } else if (s.type === 'currency') {
        if (!/^[a-z]{3}$/i.test(code)) throw bad();
        code = code.toUpperCase();
        name = d.c[code] && d.c[code][s.style === 'narrow' ? 1 : 2];
      }
      return name || (s.fallback === 'code' ? code : undefined);
    }
    resolvedOptions() {
      const s = of(this, DisplayNames);
      return { locale: s.locale, style: s.style, type: s.type, fallback: s.fallback, ...(s.type === 'language' && { languageDisplay: 'dialect' }) };
    }
  }

  const LIKELY = { en: 'Latn-US', ko: 'Kore-KR', ja: 'Jpan-JP', zh: 'Hans-CN', de: 'Latn-DE', fr: 'Latn-FR', es: 'Latn-ES', pt: 'Latn-BR', it: 'Latn-IT', ru: 'Cyrl-RU', ar: 'Arab-EG', he: 'Hebr-IL', fa: 'Arab-IR', hi: 'Deva-IN', th: 'Thai-TH', vi: 'Latn-VN', id: 'Latn-ID', tr: 'Latn-TR', nl: 'Latn-NL', pl: 'Latn-PL', sv: 'Latn-SE', uk: 'Cyrl-UA', da: 'Latn-DK', nb: 'Latn-NO', no: 'Latn-NO', fi: 'Latn-FI', cs: 'Latn-CZ', sk: 'Latn-SK', hu: 'Latn-HU', ro: 'Latn-RO', bg: 'Cyrl-BG', el: 'Grek-GR', hr: 'Latn-HR', sr: 'Cyrl-RS', sl: 'Latn-SI', lt: 'Latn-LT', lv: 'Latn-LV', et: 'Latn-EE', ca: 'Latn-ES', bn: 'Beng-BD', ms: 'Latn-MY', fil: 'Latn-PH' };
  const EXTRA = { calendar: 'ca', collation: 'co', hourCycle: 'hc', caseFirst: 'kf', numberingSystem: 'nu' };
  class Locale {
    constructor(tag, o) {
      if (typeof tag !== 'string' && (typeof tag !== 'object' || tag === null)) throw new TypeError('First argument to Intl.Locale constructor can\'t be empty or missing');
      const p = parse(String(tag));
      o = options(o);
      const check = (k, re) => { const v = pick(o, k); if (v !== undefined && !re.test(v)) throw range('Incorrect locale information provided'); return v; };
      p.language = (check('language', /^([a-z]{2,3}|[a-z]{5,8})$/i) || p.language).toLowerCase();
      const script = check('script', /^[a-z]{4}$/i), region = check('region', /^([a-z]{2}|\d{3})$/i);
      if (script) p.script = title(script);
      if (region) p.region = region.toUpperCase();
      for (const k in EXTRA) { const v = check(k, /^[a-z\d]{3,8}(-[a-z\d]{3,8})*$/i); if (v !== undefined) p.keys[EXTRA[k]] = v.toLowerCase(); }
      if (o.numeric !== undefined) p.keys.kn = o.numeric ? '' : 'false';
      PRIVATE.set(this, { kind: Locale, p });
    }
    get language() { return of(this, Locale).p.language; }
    get script() { return of(this, Locale).p.script; }
    get region() { return of(this, Locale).p.region; }
    get baseName() { return base(of(this, Locale).p); }
    get numeric() { const { keys } = of(this, Locale).p; return 'kn' in keys && keys.kn !== 'false'; }
    toString() { return full(of(this, Locale).p); }
    maximize() {
      const { p } = of(this, Locale), tw = p.language === 'zh' && (p.script === 'Hant' || /^(TW|HK|MO)$/.test(p.region));
      const [script, region] = (tw ? 'Hant-TW' : LIKELY[p.language] || '-').split('-');
      return new Locale(full({ ...p, script: p.script || script || undefined, region: p.region || region || undefined }));
    }
    minimize() {
      const { p } = of(this, Locale), whole = String(this.maximize());
      const all = [{ ...p, script: undefined, region: undefined }, { ...p, script: undefined }, { ...p, region: undefined }].map((x) => new Locale(full(x)));
      return all.find((l) => String(l.maximize()) === whole) || new Locale(full(p));
    }
    getTextInfo() { return { direction: /^(ar|fa|he|ur|yi|ps|sd|ug)$/.test(this.language) ? 'rtl' : 'ltr' }; }
    get textInfo() { return this.getTextInfo(); }
  }
  for (const k in EXTRA) defineProperty(Locale.prototype, k, { get() { return of(this, Locale).p.keys[EXTRA[k]]; }, configurable: true });

  // --- the object ---
  const Intl = create(Object.prototype, { [Symbol.toStringTag]: { value: 'Intl', configurable: true } });
  const put = (o, k, value) => defineProperty(o, k, { value, writable: true, configurable: true });
  const CLASSES = { Collator, DateTimeFormat, DisplayNames, ListFormat, Locale, NumberFormat, PluralRules, RelativeTimeFormat, Segmenter };
  for (const k in CLASSES) {
    let C = CLASSES[k];
    // These three are called without `new`, too.
    if (C === Collator || C === DateTimeFormat || C === NumberFormat) {
      const Own = C;
      C = function (...args) { return Reflect.construct(Own, args, new.target || C); };
      defineProperty(C, 'name', { value: k, configurable: true });
      defineProperty(C, 'length', { value: 0, configurable: true });
      defineProperty(C, 'prototype', { value: Own.prototype, writable: false });
      put(Own.prototype, 'constructor', C);
    } else defineProperty(C, 'length', { value: C === Locale ? 1 : C === DisplayNames ? 2 : 0, configurable: true });
    if (C !== Locale) put(C, 'supportedLocalesOf', { supportedLocalesOf(locales) { return supported(locales); } }.supportedLocalesOf);
    defineProperty(C.prototype, Symbol.toStringTag, { value: `Intl.${k}`, configurable: true });
    put(Intl, k, C);
  }
  const VALUES = { calendar: () => ['gregory'], collation: () => ['default'], currency: () => Object.keys(data(parse('en')).c).sort(), numberingSystem: () => [...Object.keys(ZERO), 'latn'].sort(),
    timeZone: () => ['UTC', n.zone()].filter((z, i, all) => all.indexOf(z) === i).sort(), unit: () => Object.keys(data(parse('en')).u).filter((u) => !u.includes('-per-')).sort() };
  const own = {
    getCanonicalLocales(locales) { return canonical(locales); },
    supportedValuesOf(key) { if (!Object.hasOwn(VALUES, key)) throw range(`Invalid key : ${key}`); return VALUES[key](); },
  };
  for (const k in own) put(Intl, k, own[k]);

  // What the methods use: a formatter for the last few arguments is kept.
  const kept = new Map();
  const cached = (kind, locales, o, make) => {
    if ((locales !== undefined && typeof locales !== 'string') || o !== undefined) return make();
    const key = kind + locales;
    if (!kept.has(key)) { if (kept.size > 20) kept.clear(); kept.set(key, make()); }
    return kept.get(key);
  };
  const amount = (valueOf) => (self, locales, o) => join(numberParts(cached('n', locales, o, () => PRIVATE.get(new NumberFormat(locales, o))), valueOf.call(self)));
  const { getTime } = Date.prototype;
  const date = (need, add) => (self, locales, o) => {
    const ms = getTime.call(self);
    return Number.isNaN(ms) ? 'Invalid Date' : join(dateParts(cached(need + add, locales, o, () => dateState(locales, o, need, add)), ms));
  };
  return {
    Intl,
    number: amount(Number.prototype.valueOf),
    bigint: amount(BigInt.prototype.valueOf),
    date: date('any', 'all'),
    day: date('date', 'date'),
    time: date('time', 'time'),
    compare: (a, b, locales, o) => collate(cached('c', locales, o, () => PRIVATE.get(new Collator(locales, o))), a, b),
  };
})
