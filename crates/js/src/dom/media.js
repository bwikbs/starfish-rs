// E143-M2: `<audio>`, `<video>` (HTML §4.8.11) and their text tracks, over the
// natives of `media.rs`. The engine decodes no audio or video, so a media
// resource ends as one of an unsupported format does in a browser: an `error`
// event, `error.code` 4 and a rejected `play()`. Text tracks are complete but
// for the clock: cues load, sort and answer scripts, and none is ever active.
// shortcut: cues are not painted, `getCueAsHTML()`, regions and the
// `removetrack` event are missing; add them with a media player.
(function (native) {
  'use strict';
  const g = globalThis;
  const define = Object.defineProperty;
  const { getAttribute, setAttribute, hasAttribute, removeAttribute } = g.Element.prototype;
  const { EventTarget, HTMLMediaElement } = g;
  const Media = HTMLMediaElement.prototype, Track = g.HTMLTrackElement;
  const dispatch = EventTarget.prototype.dispatchEvent, fetch = g.fetch;
  const KEY = {};
  const accessor = (p, k, get, set) =>
    define(p, k, { get, set, enumerable: true, configurable: true });
  const methods = (p, obj) => {
    for (const k of Object.keys(obj)) define(p, k,
      { value: obj[k], writable: true, enumerable: true, configurable: true });
  };
  const constants = (list, targets) =>
    list.forEach((k, i) =>
      { for (const t of targets) define(t, k, { value: i, enumerable: true }); });
  const task = (f) => g.setTimeout(f, 0);
  const fire = (target, ev) => {
    ev.__sf_trusted = true;
    dispatch.call(target, ev);
  };
  const finite = (v) => {
    v = Number(v);
    if (!Number.isFinite(v)) throw new TypeError('The provided double value is non-finite.');
    return v;
  };
  const handlers = (proto, ...types) => {
    for (const type of types) {
      accessor(proto, 'on' + type, function () { return native.handler(this, type); },
        function (v) { native.setHandler(this, type, v); });
    }
  };
  // A live list of `list()`, read as `proto[i]`.
  const indexed = (o, list) => new Proxy(o, {
    get(t, k) { const i = typeof k === 'string' && /^\d+$/.test(k); return i
      ? list()[k] : Reflect.get(t, k, t); },
    has(t, k) { return typeof k === 'string' && /^\d+$/.test(k) ? k in list() : k in t; },
    ownKeys(t) { return [...list().keys()].map(String).concat(Reflect.ownKeys(t)); },
    getOwnPropertyDescriptor(t, k) {
      const own = Reflect.getOwnPropertyDescriptor(t, k);
      return own || (typeof k === 'string' && /^\d+$/.test(k) && k in list()
        ? { value: list()[k], enumerable: true, configurable: true } : undefined);
    },
  });

  // --- Cues ---
  const CUE = new WeakMap(), TT = new WeakMap(), LIST = new WeakMap();
  class TextTrackCue extends EventTarget {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); super(); }
    get track() { return CUE.get(this).track; }
    get id() { return CUE.get(this).id; }
    set id(v) { CUE.get(this).id = String(v); }
    get startTime() { return CUE.get(this).start; }
    set startTime(v) { CUE.get(this).start = finite(v); }
    get endTime() { return CUE.get(this).end; }
    set endTime(v) { v = Number(v);
      if (Number.isNaN(v) || v === -Infinity) throw new TypeError('The end time is not a number.');
        CUE.get(this).end = v; }
    get pauseOnExit() { return CUE.get(this).pause; }
    set pauseOnExit(v) { CUE.get(this).pause = !!v; }
  }
  handlers(TextTrackCue.prototype, 'enter', 'exit');
  class VTTCue extends TextTrackCue {
    constructor(start, end, text) {
      if (arguments.length < 3) {
        throw new TypeError("Failed to construct 'VTTCue': 3 arguments required");
      }
      super(KEY);
      CUE.set(this, { track: null, id: '', pause: false, text: String(text), region: null,
        vertical: '', snapToLines: true,
        line: 'auto', lineAlign: 'start', position: 'auto', positionAlign: 'auto', size: 100,
          align: 'center' });
      this.startTime = start;
      this.endTime = end;
    }
    get text() { return CUE.get(this).text; }
    set text(v) { CUE.get(this).text = String(v); }
    get region() { return CUE.get(this).region; }
    set region(v) { CUE.get(this).region = v; }
    get snapToLines() { return CUE.get(this).snapToLines; }
    set snapToLines(v) { CUE.get(this).snapToLines = !!v; }
    get size() { return CUE.get(this).size; }
    set size(v) { CUE.get(this).size = percent(v); }
  }
  const percent = (v) => {
    v = finite(v);
    if (v < 0 || v > 100) {
      throw new g.DOMException('The value (' + v + ') is not between 0 and 100.', 'IndexSizeError');
    }
    return v;
  };
  for (const [k, read] of [['line', finite], ['position', percent]]) {
    accessor(VTTCue.prototype, k, function () { return CUE.get(this)[k]; },
      function (v) { CUE.get(this)[k] = v === 'auto' ? v : read(v); });
  }
  const WORDS = { vertical: ['', 'rl', 'lr'], lineAlign: ['start', 'center', 'end'],
    positionAlign: ['line-left', 'center', 'line-right', 'auto'],
      align: ['start', 'center', 'end', 'left', 'right'] };
  for (const k of Object.keys(WORDS)) {
    accessor(VTTCue.prototype, k, function () { return CUE.get(this)[k]; },
      function (v) { v = String(v); if (WORDS[k].includes(v)) CUE.get(this)[k] = v; });
  }
  class TextTrackCueList {
    constructor(k, list) { if (k !== KEY) throw new TypeError('Illegal constructor');
      LIST.set(this, list); }
    get length() { return LIST.get(this)().length; }
    getCueById(id) { id = String(id);
      return (id !== '' && LIST.get(this)().find((c) => c.id === id)) || null; }
    [Symbol.iterator]() { return LIST.get(this)()[Symbol.iterator](); }
  }
  const cueList = (list) => {
    const l = new TextTrackCueList(KEY, list), p = indexed(l, list);
    LIST.set(p, list);
    return p;
  };

  // --- WebVTT files (WebVTT §4) ---
  const seconds = (s) => {
    const m = /^(?:(\d{2,}):)?([0-5]\d):([0-5]\d)\.(\d{3})$/.exec(s);
    return m ? (m[1] || 0) * 3600 + m[2] * 60 + Number(m[3]) + m[4] / 1000 : null;
  };
  const settings = (cue, text) => {
    for (const word of text.split(/[\t ]+/)) {
      const at = word.indexOf(':');
      if (at < 1 || at === word.length - 1) continue;
      const [value, align] = word.slice(at + 1).split(',');
      const n = /^\d+(\.\d+)?%$/.test(value) && parseFloat(value) <= 100 ? parseFloat(value) : null;
      switch (word.slice(0, at)) {
        case 'vertical': cue.vertical = value; break;
        case 'align': cue.align = value; break;
        case 'size': if (n !== null) cue.size = n; break;
        case 'position': if (n !== null) { cue.position = n; if (align) cue.positionAlign = align;
          } break;
        case 'line':
          if (n !== null) { cue.line = n; cue.snapToLines = false;
            } else if (/^-?\d+$/.test(value)) cue.line = Number(value); else break;
          if (align) cue.lineAlign = align;
          break;
        default:
      }
    }
  };
  // The cues of a file; null when it is none.
  const parse = (text) => {
    const lines = text.replace(/^\uFEFF/, '').replace(/\0/g, '\uFFFD').split(/\r\n|\n|\r/);
    if (!/^WEBVTT(?![^\t ])/.test(lines[0])) return null;
    const cues = [];
    let i = 1;
    while (i < lines.length && lines[i] !== '' && !lines[i].includes('-->')) i++; // the header
    while (i < lines.length) {
      if (lines[i] === '') { i++; continue; }
      let id = '';
      if (!lines[i].includes('-->')) {
        id = lines[i++];
        if (i >= lines.length || !lines[i].includes('-->')) { // a note, a style or a region
          while (i < lines.length && lines[i] !== '') i++;
          continue;
        }
      }
      const m = /^[\t\f ]*([\d:.]+)[\t\f ]*-->[\t\f ]*([\d:.]+)(?:[\t\f ]+(.*))?$/.exec(lines[i++]);
      const start = m && seconds(m[1]), end = m && seconds(m[2]);
      const body = [];
      while (i < lines.length && lines[i] !== ''
        && !lines[i].includes('-->')) body.push(lines[i++]);
      if (!m || start === null || end === null) continue;
      const cue = new VTTCue(start, end, body.join('\n'));
      cue.id = id;
      settings(cue, m[3] || '');
      cues.push(cue);
    }
    return cues;
  };

  // --- Text tracks ---
  const MODES = ['disabled', 'hidden', 'showing'],
    KINDS = ['subtitles', 'captions', 'descriptions', 'chapters', 'metadata'];
  const isMedia = (e) => e instanceof HTMLMediaElement;
  class TextTrack extends EventTarget {
    // `el`: its `<track>`, whose attributes it shows.
    constructor(k, el, kind, label, language) {
      if (k !== KEY) throw new TypeError('Illegal constructor');
      super();
      const s = { el, kind, label, language, mode: 'disabled', cues: [], state: 0, turn: 0,
        url: null };
      // Text track cue order: by start, the longer one first, as added.
      s.list = cueList(() =>
        s.cues.sort((a, b) => a.startTime - b.startTime || b.endTime - a.endTime));
      s.active = cueList(() => []);
      TT.set(this, s);
    }
    get kind() { const s = TT.get(this); return s.el ? s.el.kind : s.kind; }
    get label() { const s = TT.get(this); return s.el ? s.el.label : s.label; }
    get language() { const s = TT.get(this); return s.el ? s.el.srclang : s.language; }
    get id() { const s = TT.get(this); return s.el ? s.el.id : ''; }
    get inBandMetadataTrackDispatchType() { return ''; }
    get mode() { return TT.get(this).mode; }
    set mode(v) {
      const s = TT.get(this);
      v = String(v);
      if (!MODES.includes(v) || v === s.mode) return;
      s.mode = v;
      const media = s.el ? s.el.parentNode : s.media;
      if (isMedia(media)) task(() => fire(media.textTracks, new g.Event('change')));
      load(this);
    }
    get cues() { const s = TT.get(this); return s.mode === 'disabled' ? null : s.list; }
    get activeCues() { const s = TT.get(this); return s.mode === 'disabled' ? null : s.active; }
    addCue(cue) {
      const c = CUE.get(cue);
      if (!c) throw new TypeError("parameter 1 is not of type 'TextTrackCue'.");
      if (c.track) c.track.removeCue(cue);
      c.track = this;
      TT.get(this).cues.push(cue);
    }
    removeCue(cue) {
      const c = CUE.get(cue), s = TT.get(this);
      if (!c) throw new TypeError("parameter 1 is not of type 'TextTrackCue'.");
      if (c.track !== this) throw new g.DOMException('The cue is not in this track.',
        'NotFoundError');
      c.track = null;
      s.cues.splice(s.cues.indexOf(cue), 1);
    }
  }
  handlers(TextTrack.prototype, 'cuechange');
  const clear = (track) => { for (const c of TT.get(track).cues.slice()) track.removeCue(c); };
  // "Start the track processing model": the file of a `<track>` that is not
  // disabled, in a media element, is read once for each URL.
  function load(track) {
    const s = TT.get(track);
    if (!s.el || s.mode === 'disabled' || !isMedia(s.el.parentNode)) return;
    const src = getAttribute.call(s.el, 'src');
    if (s.state !== 0 || src === null) return;
    s.state = 1;
    const turn = ++s.turn, el = s.el;
    const end = (cues) => {
      if (turn !== s.turn) return; // another URL since
      if (cues) for (const c of cues) track.addCue(c);
      s.state = cues ? 2 : 3;
      fire(el, new g.Event(cues ? 'load' : 'error'));
    };
    Promise.resolve().then(() => {
      if (turn !== s.turn) return undefined;
      const cors = isMedia(el.parentNode) ? el.parentNode.crossOrigin : null;
      if (src === '') return task(() => end(null));
      const how = cors === null ? { mode: 'same-origin', credentials: 'include' }
        : { mode: 'cors', credentials: cors === 'anonymous' ? 'same-origin' : 'include' };
      return fetch(new g.URL(src, el.baseURI).href, how).then((r) => (r.ok ? r.text() : null))
        .then((text) => end(text === null ? null : parse(text)));
    }).catch(() => end(null));
  }
  accessor(Track.prototype, 'track', function () { return trackOf(this); });
  accessor(Track.prototype, 'readyState', function () { return TT.get(trackOf(this)).state; });
  constants(['NONE', 'LOADING', 'LOADED', 'ERROR'], [Track, Track.prototype]);
  const TRACKS = new WeakMap();
  const trackOf = (el) => {
    let t = TRACKS.get(el);
    if (!t) {
      t = new TextTrack(KEY, el);
      TT.get(t).url = getAttribute.call(el, 'src');
      TRACKS.set(el, t);
    }
    return t;
  };
  // `src` was set, or the element came to a parent.
  const trackChanged = (el) => {
    const t = trackOf(el), s = TT.get(t), src = getAttribute.call(el, 'src'), media = el.parentNode;
    if (src !== s.url) {
      s.url = src;
      s.state = 0;
      s.turn++;
      clear(t);
    }
    if (isMedia(media) && s.media !== media) {
      s.media = media;
      task(() => fire(media.textTracks, new g.TrackEvent('addtrack', { track: t })));
      task(() => chooseTracks(media));
    }
    load(t);
  };
  // Automatic track selection: the first default track of a kind, once.
  const chooseTracks = (media) => {
    const m = MEDIA.get(media) || state(media);
    if (m.chosen) return;
    m.chosen = true;
    const all = tracksOf(media).filter((t) =>
      { const s = TT.get(t); return s.el && s.el.default; });
    for (const [kinds, mode] of [[['subtitles', 'captions'], 'showing'], [['chapters'], 'hidden'],
      [['descriptions'], 'hidden']]) {
      const t = all.find((t) => kinds.includes(t.kind));
      if (t && t.mode === 'disabled') t.mode = mode;
    }
    for (const t of all) if (t.kind === 'metadata' && t.mode === 'disabled') t.mode = 'hidden';
  };
  const tracksOf = (media) => {
    const own = [...media.children].filter((c) => c instanceof Track).map(trackOf);
    return own.concat(state(media).added);
  };
  class TextTrackList extends EventTarget {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); super(); }
    get length() { return LIST.get(this)().length; }
    getTrackById(id) { id = String(id); return LIST.get(this)().find((t) => t.id === id) || null; }
    [Symbol.iterator]() { return LIST.get(this)()[Symbol.iterator](); }
  }
  handlers(TextTrackList.prototype, 'change', 'addtrack', 'removetrack');
  class TrackEvent extends g.Event {
    constructor(type, init) {
      super(type, init);
      define(this, '__sf_track', { value: (init && init.track) || null });
    }
    get track() { return this.__sf_track; }
  }
  class TimeRanges {
    constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); }
    get length() { return 0; }
    start() { throw new g.DOMException('The index is not in the allowed range.', 'IndexSizeError');
      }
    end() { throw new g.DOMException('The index is not in the allowed range.', 'IndexSizeError'); }
  }
  class MediaError {
    constructor(k, code) { if (k !== KEY) throw new TypeError('Illegal constructor');
      define(this, '__sf_code', { value: code }); }
    get code() { return this.__sf_code; }
    get message() { return 'The media format is not supported.'; }
  }
  constants([, 'MEDIA_ERR_ABORTED', 'MEDIA_ERR_NETWORK', 'MEDIA_ERR_DECODE',
    'MEDIA_ERR_SRC_NOT_SUPPORTED'], [MediaError, MediaError.prototype]);

  // --- Media elements ---
  const NETWORK = ['NETWORK_EMPTY', 'NETWORK_IDLE', 'NETWORK_LOADING', 'NETWORK_NO_SOURCE'];
  const [EMPTY, IDLE, LOADING, NO_SOURCE] = [0, 1, 2, 3];
  constants(NETWORK, [HTMLMediaElement, Media]);
  constants(['HAVE_NOTHING', 'HAVE_METADATA', 'HAVE_CURRENT_DATA', 'HAVE_FUTURE_DATA',
    'HAVE_ENOUGH_DATA'], [HTMLMediaElement, Media]);
  const MEDIA = new WeakMap();
  const state = (e) => {
    let m = MEDIA.get(e);
    if (!m) {
      if (!isMedia(e)) throw new TypeError('Illegal invocation');
      m = { network: EMPTY, error: null, paused: true, volume: 1, muted: null, rate: 1,
        defaultRate: 1, at: 0, turn: 0, pick: 0,
        plays: [], added: [], chosen: false, src: null, current: '' };
      MEDIA.set(e, m);
      // The parser gave it something to load before any script saw it.
      m.src = getAttribute.call(e, 'src');
      if (m.src !== null || sources(e).length) select(e);
    }
    return m;
  };
  // Dropped when load() runs before it does.
  const queue = (e, f) =>
    { const m = state(e), turn = m.turn; task(() => { if (m.turn === turn) f(); }); };
  const event = (e, type) => queue(e, () => fire(e, new g.Event(type)));
  const reject = (m, name, message) =>
    { for (const [, no] of m.plays.splice(0)) no(new g.DOMException(message, name)); };
  const sources = (e) => [...e.children].filter((c) => c instanceof g.HTMLSourceElement);
  // The resource selection algorithm; no resource is supported, so none is fetched.
  const select = (e) => {
    const m = state(e), turn = ++m.pick;
    m.network = NO_SOURCE;
    Promise.resolve().then(() => {
      if (turn !== m.pick) return;
      const src = getAttribute.call(e, 'src'), from = src === null ? sources(e) : [];
      if (src === null && !from.length) { m.network = EMPTY; return; }
      m.network = LOADING;
      event(e, 'loadstart');
      if (src !== null && src !== '') m.current = e.src;
      if (src !== null && src !== '' && getAttribute.call(e, 'preload') === 'none' && m.paused
        && !e.autoplay) {
        m.network = IDLE; // until play()
        event(e, 'suspend');
        return;
      }
      if (src !== null) return fail(e);
      for (const s of from) queue(e, () => { m.current = s.src; fire(s, new g.Event('error')); });
      queue(e, () => { m.network = NO_SOURCE; });
    });
  };
  const fail = (e) => queue(e, () => {
    const m = state(e);
    m.error = new MediaError(KEY, 4);
    m.network = NO_SOURCE;
    fire(e, new g.Event('error'));
    reject(m, 'NotSupportedError', 'The element has no supported sources.');
  });
  const reset = (e) => {
    const m = state(e);
    m.turn++;
    reject(m, 'AbortError', 'The play() request was interrupted by a new load request.');
    if (m.network !== EMPTY) event(e, 'emptied');
    Object.assign(m, { error: null, paused: true, rate: m.defaultRate, at: 0, current: '' });
    select(e);
  };
  const get = (k, read, set) =>
    accessor(Media, k, function () { return read(state(this), this); }, set
      && function (v) { set(state(this), v, this); });
  get('error', (m) => m.error);
  get('networkState', (m) => m.network);
  get('readyState', () => 0);
  get('currentSrc', (m) => m.current);
  get('paused', (m) => m.paused);
  for (const k of ['ended', 'seeking']) get(k, () => false);
  get('duration', () => NaN);
  get('currentTime', (m) => m.at, (m, v) => { m.at = finite(v); });
  for (const k of ['buffered', 'played', 'seekable']) get(k, () => new TimeRanges(KEY));
  const rate = (k, own) =>
    get(k, (m) => m[own], (m, v, e) =>
      { v = finite(v); if (v !== m[own]) { m[own] = v; event(e, 'ratechange'); } });
  rate('playbackRate', 'rate');
  rate('defaultPlaybackRate', 'defaultRate');
  get('preservesPitch', (m) => m.pitch !== false, (m, v) => { m.pitch = !!v; });
  get('volume', (m) => m.volume, (m, v, e) => {
    v = finite(v);
    if (v < 0 || v > 1) {
      throw new g.DOMException('The volume provided (' + v + ') is outside the range [0, 1].',
        'IndexSizeError');
    }
    if (v !== m.volume) { m.volume = v; event(e, 'volumechange'); }
  });
  // The attribute is the state until a script sets it.
  const muted = (m, e) => (m.muted === null ? hasAttribute.call(e, 'muted') : m.muted);
  get('muted', muted, (m, v, e) =>
    { const was = muted(m, e); m.muted = !!v; if (m.muted !== was) event(e, 'volumechange'); });
  accessor(Media, 'srcObject', function () { return state(this).object || null; }, function (v) {
    state(this).object = v;
    reset(this);
  });
  accessor(Media, 'textTracks', function () {
    const m = state(this);
    if (!m.tracks) {
      const l = new TextTrackList(KEY), list = () => tracksOf(this);
      LIST.set(l, list);
      m.tracks = indexed(l, list);
      LIST.set(m.tracks, list);
    }
    return m.tracks;
  });
  methods(Media, {
    canPlayType() { return ''; },
    load() { reset(this); },
    play() {
      const m = state(this);
      if (m.error) {
        return Promise.reject(new g.DOMException('The element has no supported sources.',
          'NotSupportedError'));
      }
      const promise = new Promise((ok, no) => m.plays.push([ok, no]));
      const idle = m.network === IDLE;
      if (m.network === EMPTY) select(this);
      if (m.paused) { m.paused = false; event(this, 'play'); event(this, 'waiting'); }
      if (idle) { m.network = LOADING; fail(this); }
      return promise;
    },
    pause() {
      const m = state(this);
      if (m.network === EMPTY) select(this);
      if (m.paused) return;
      m.paused = true;
      event(this, 'timeupdate');
      event(this, 'pause');
      reject(m, 'AbortError', 'The play() request was interrupted by a call to pause().');
    },
    addTextTrack(kind, label, language) {
      if (!KINDS.includes(String(kind))) {
        throw new TypeError("The provided value '" + kind + "' is not a valid TextTrackKind.");
      }
      const t = new TextTrack(KEY, null, String(kind), label === undefined ? '' : String(label),
        language === undefined ? '' : String(language));
      Object.assign(TT.get(t), { mode: 'hidden', state: 2, media: this });
      state(this).added.push(t);
      task(() => fire(this.textTracks, new g.TrackEvent('addtrack', { track: t })));
      return t;
    },
  });
  for (const k of ['videoWidth', 'videoHeight']) accessor(g.HTMLVideoElement.prototype, k, () => 0);

  // An attribute of `e` changed, or it came into a tree.
  const others = native.onElement((e, opened) => {
    if (e.localName === 'details') return others(e, opened); // html.js
    if (e instanceof Track) return trackChanged(e);
    if (isMedia(e)) {
      const m = state(e), src = getAttribute.call(e, 'src');
      if (src !== m.src) {
        m.src = src;
        if (src !== null) reset(e);
      } else if (m.network === EMPTY && (src !== null || sources(e).length)) select(e);
      for (const c of e.children) if (c instanceof Track) trackChanged(c);
      return undefined;
    }
    const media = e.parentNode;
    if (isMedia(media) && getAttribute.call(media, 'src') === null
      && state(media).network === EMPTY) select(media);
    return undefined;
  });

  const ifaces = { TextTrackCue, VTTCue, TextTrackCueList, TextTrack, TextTrackList, TrackEvent,
    TimeRanges, MediaError };
  for (const [name, C] of Object.entries(ifaces)) {
    define(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    define(g, name, { value: C, writable: true, configurable: true });
  }
})
