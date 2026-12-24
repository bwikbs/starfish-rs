#!/usr/bin/env python3
"""locales.py [chrome]: write crates/js/src/intl/*.json, the words and patterns of `Intl`, from
what the installed Chrome says (locales.html). A file holds what differs from its parent's."""
import html, json, pathlib, re, subprocess, sys, tempfile

HERE = pathlib.Path(__file__).parent
OUT = HERE.parent.parent / "crates/js/src/intl"
LANGUAGES = (
    "en ko ja zh de fr es pt it nl pl ru uk tr sv da nb fi cs sk hu ro bg el hr sr sl lt lv et ca"
    " ar he hi bn th vi id ms fil"
).split()
# By locale: whose file it adds to. A language adds to English.
REGIONS = {
    "en-GB": "en", "en-CA": "en", "en-AU": "en-GB", "en-NZ": "en-GB", "en-IE": "en-GB", "en-IN": "en-GB",
    "en-ZA": "en-GB", "en-SG": "en-GB", "en-HK": "en-GB", "zh-TW": "zh", "zh-HK": "zh-TW", "de-AT": "de",
    "de-CH": "de", "fr-CA": "fr", "fr-CH": "fr", "fr-BE": "fr", "es-419": "es", "es-MX": "es-419",
    "es-US": "es-419", "es-AR": "es-419", "es-CO": "es-419", "es-CL": "es-419", "es-PE": "es-419",
    "pt-PT": "pt", "nl-BE": "nl", "it-CH": "it", "ar-EG": "ar", "ar-SA": "ar-EG",
}


def less(a, b):
    """What `a` has that `b` does not, by key; null for what only `b` has."""
    if not (isinstance(a, dict) and isinstance(b, dict)):
        return a
    return {k: less(a.get(k), b.get(k)) for k in [*a, *b] if a.get(k) != b.get(k)}


def main():
    names = LANGUAGES + list(REGIONS)
    with tempfile.TemporaryDirectory() as tmp:
        page = pathlib.Path(tmp, "page.html")
        page.write_text((HERE / "locales.html").read_text().replace("LOCALES;", json.dumps(names) + ";"))
        chrome = sys.argv[1] if len(sys.argv) > 1 else "google-chrome"
        flags = ["--headless=new", "--disable-gpu", f"--user-data-dir={tmp}/profile", "--virtual-time-budget=60000"]
        dom = subprocess.run([chrome, *flags, "--dump-dom", page.as_uri()], capture_output=True, text=True, timeout=300).stdout
    found = re.search("<pre>(.*)</pre>", dom, re.S)
    if not found:
        sys.exit(dom[-800:])
    data = json.loads(html.unescape(found[1]))
    for name in names:
        parent = REGIONS.get(name, "en")
        own = data[name] if name == "en" else less(data[name], data[parent])
        text = json.dumps(own, ensure_ascii=False, separators=(",", ":"))
        # The parent first, for `build.rs` and `intl.js`.
        (OUT / f"{name}.json").write_text(text.replace("{", f'{{"parent":"{parent}",', 1) + "\n" if name != "en" else text + "\n")
        for odd in sorted(set(re.findall(r"\{\?[^}]*\}", text))):
            print(name, "not understood:", odd)
        for key, marks in (("z", "#"), ("dz", "#"), ("J", "#@"), ("j", "#@")):
            value = data[name][key]
            for text in {"z": [value], "dz": [value], "J": value}.get(key) or value.values():
                if any(m not in text for m in marks):
                    print(name, "no place for a part:", key, text)
    print(sum((OUT / f"{n}.json").stat().st_size for n in names), "bytes,", len(names), "files")


main()
