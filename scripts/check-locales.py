#!/usr/bin/env python3
"""Validates Quadrant's locale files, languages.json, and crowdin.yml, and
reports per-language translation coverage.

    python3 scripts/check-locales.py            # check everything and print table
    python3 scripts/check-locales.py --summary  # also append table to $GITHUB_STEP_SUMMARY
"""

from __future__ import annotations

import json
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MIN_COMPLETION_PERCENT = 70
PLURAL_SUFFIXES = ("_zero", "_one", "_two", "_few", "_many", "_other")
VALID_PLURALS = {
    "one_other",
    "one_zero_other",
    "other",
    "east_slavic",
    "polish",
    "west_slavic",
    "romanian",
    "lithuanian",
    "latvian",
    "slovenian",
    "arabic",
    "hebrew",
    "irish",
    "welsh",
}


def split_plural(key: str) -> tuple[str, str | None]:
    for suffix in PLURAL_SUFFIXES:
        if key.endswith(suffix):
            return key[: -len(suffix)], suffix
    return key, None


def extract_placeholders(text: str) -> tuple[frozenset[str], str | None]:
    names: set[str] = set()
    rest = text
    while True:
        start = rest.find("{{")
        if start == -1:
            break
        after = rest[start + 2 :]
        end = after.find("}}")
        if end == -1:
            return frozenset(), f"unclosed placeholder in {text!r}"
        name = after[:end]
        if not name or "{" in name or "}" in name:
            return frozenset(), f"malformed placeholder {{{{{name}}}}} in {text!r}"
        names.add(name)
        rest = after[end + 2 :]
    if "}}" in rest:
        return frozenset(), f"stray closing braces in {text!r}"
    return frozenset(names), None


def parse_crowdin_mapped_codes(crowdin_text: str) -> list[str]:
    """Extracts right-hand codes under `languages_mapping:` in crowdin.yml."""
    codes: list[str] = []
    in_mapping = False
    mapping_indent = -1
    for line in crowdin_text.splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        indent = len(line) - len(line.lstrip(" "))
        if stripped == "languages_mapping:":
            in_mapping = True
            mapping_indent = indent
            continue
        if in_mapping:
            if indent <= mapping_indent:
                in_mapping = False
                continue
            if ":" in stripped and not stripped.endswith(":"):
                _, rhs = stripped.split(":", 1)
                code = rhs.strip().strip("\"'")
                if code:
                    codes.append(code)
    return codes


def check_root(root: Path) -> tuple[list[str], list[dict[str, object]]]:
    """Validates `root/locales` and `root/crowdin.yml`.

    Returns `(problems, rows)` where `rows` summarizes every translation file.
    """
    locales_dir = root / "locales"
    catalog_path = locales_dir / "languages.json"
    english_path = locales_dir / "en.json"
    crowdin_path = root / "crowdin.yml"
    problems: list[str] = []
    rows: list[dict[str, object]] = []

    try:
        catalog = json.loads(catalog_path.read_text(encoding="utf-8"))
    except Exception as exc:
        return [f"{catalog_path}: {exc}"], rows

    if not isinstance(catalog, list) or not catalog:
        return [f"{catalog_path}: must be a non-empty JSON array"], rows

    by_code: dict[str, dict[str, object]] = {}
    for index, entry in enumerate(catalog):
        if not isinstance(entry, dict):
            problems.append(f"languages.json[{index}]: entry must be an object")
            continue
        code = entry.get("code")
        native = entry.get("nativeName")
        plural = entry.get("plural")
        if not isinstance(code, str) or not code.strip():
            problems.append(f"languages.json[{index}]: missing string code")
            continue
        if index == 0 and code != "en":
            problems.append(f"languages.json[0]: first language must be 'en', got {code!r}")
        if code in by_code:
            problems.append(f"languages.json: duplicate language code {code!r}")
        by_code[code] = entry
        if not isinstance(native, str) or not native.strip():
            problems.append(f"languages.json[{code}]: missing nativeName")
        if plural not in VALID_PLURALS:
            problems.append(f"languages.json[{code}]: invalid plural rule {plural!r}")
        compact = entry.get("compact")
        if compact is not None:
            if (
                not isinstance(compact, dict)
                or not isinstance(compact.get("decimal"), str)
                or len(compact["decimal"]) != 1
                or not isinstance(compact.get("units"), list)
                or len(compact["units"]) != 4
                or not all(isinstance(u, str) and u for u in compact["units"])
            ):
                problems.append(f"languages.json[{code}]: invalid compact formatting")

    if crowdin_path.is_file():
        crowdin_text = crowdin_path.read_text(encoding="utf-8")
        if "/locales/en.json" not in crowdin_text:
            problems.append("crowdin.yml: expected source /locales/en.json")
        if "i18next_json" not in crowdin_text:
            problems.append("crowdin.yml: expected type i18next_json")
        if (
            re.search(r"(?m)^\s*skip_untranslated_strings:\s*true\b", crowdin_text)
            and re.search(r"(?m)^\s*skip_untranslated_files:\s*true\b", crowdin_text)
        ):
            problems.append(
                "crowdin.yml: skip_untranslated_strings and skip_untranslated_files are mutually exclusive"
            )
        for mapped in parse_crowdin_mapped_codes(crowdin_text):
            if mapped not in by_code:
                problems.append(
                    f"crowdin.yml: mapped code {mapped!r} is missing from locales/languages.json"
                )
    else:
        problems.append("crowdin.yml: file is missing")

    try:
        english = json.loads(english_path.read_text(encoding="utf-8"))
    except Exception as exc:
        return problems + [f"{english_path}: {exc}"], rows

    if not isinstance(english, dict) or not english:
        return problems + [f"{english_path}: must be a non-empty JSON object"], rows

    english_ph: dict[str, frozenset[str]] = {}
    english_bases: dict[str, set[frozenset[str]]] = {}
    english_plural_bases: set[str] = set()
    for key, value in english.items():
        if not isinstance(value, str) or not value.strip():
            problems.append(f"en.json[{key}]: value must be a non-empty string")
            continue
        ph, err = extract_placeholders(value)
        if err:
            problems.append(f"en.json[{key}]: {err}")
            continue
        english_ph[key] = ph
        base, suffix = split_plural(key)
        english_bases.setdefault(base, set()).add(ph)
        if suffix is not None:
            english_plural_bases.add(base)

    # Crowdin drops both shapes from what it exports.
    for key in english:
        if key.endswith("_zero"):
            problems.append(f"en.json[{key}]: give the text for zero a key of its own")
        if key in english_plural_bases:
            problems.append(f"en.json[{key}]: a plural family cannot also have a bare key")

    total_bases = max(len(english_bases), 1)
    rows.append(
        {
            "code": "en",
            "native_name": by_code.get("en", {}).get("nativeName", "English"),
            "translated": len(english_bases),
            "total": len(english_bases),
            "percent": 100,
            "shipped": True,
        }
    )

    for path in sorted(locales_dir.glob("*.json")):
        code = path.stem
        if code in ("languages", "en"):
            continue
        if code not in by_code:
            problems.append(f"{path.name}: language {code!r} is not listed in locales/languages.json")
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except Exception as exc:
            problems.append(f"{path.name}: invalid JSON: {exc}")
            continue
        if not isinstance(data, dict):
            problems.append(f"{path.name}: root must be a JSON object")
            continue

        translated_bases: set[str] = set()
        for key, value in data.items():
            if not isinstance(value, str):
                problems.append(f"{path.name}[{key}]: value must be a string")
                continue
            # Crowdin exports untranslated JSON keys as empty strings when
            # skip_untranslated_strings is enabled; runtime falls back to English.
            if not value.strip():
                continue
            ph, err = extract_placeholders(value)
            if err:
                problems.append(f"{path.name}[{key}]: {err}")
                continue
            base, suffix = split_plural(key)
            if suffix is not None and base in english_plural_bases:
                # `t_count` always provides `{{count}}` beside the family's
                # placeholders: English `_one` may omit `{{count}}` ("1" only),
                # while Slavic `_one` applies to 21, 31, … and includes it.
                family_ph = frozenset().union(*english_bases[base])
                non_count_expected = family_ph - {"count"}
                non_count_got = ph - {"count"}
                if non_count_got != non_count_expected:
                    problems.append(
                        f"{path.name}[{key}]: plural placeholders {sorted(ph)} != expected {sorted(non_count_expected)} (+ optional 'count')"
                    )
                translated_bases.add(base)
            elif key in english_ph:
                expected = english_ph[key]
                if ph != expected:
                    problems.append(
                        f"{path.name}[{key}]: placeholders {sorted(ph)} != expected {sorted(expected)}"
                    )
                translated_bases.add(base)
            else:
                problems.append(f"{path.name}[{key}]: unknown key not present in en.json")

        matched = len(translated_bases & set(english_bases))
        percent = min(100, (matched * 100) // total_bases)
        rows.append(
            {
                "code": code,
                "native_name": by_code.get(code, {}).get("nativeName", code),
                "translated": matched,
                "total": len(english_bases),
                "percent": percent,
                "shipped": percent >= MIN_COMPLETION_PERCENT,
            }
        )

    return problems, rows


def format_markdown_table(rows: list[dict[str, object]]) -> str:
    lines = [
        "### Translation coverage",
        "",
        "| Code | Language | Base keys | Coverage | Status |",
        "| --- | --- | ---: | ---: | --- |",
    ]
    for row in rows:
        status = "shipped" if row["shipped"] else f"below {MIN_COMPLETION_PERCENT}% (not shipped)"
        lines.append(
            f"| `{row['code']}` | {row['native_name']} | {row['translated']}/{row['total']} | {row['percent']}% | {status} |"
        )
    return "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:
    write_summary = "--summary" in argv
    problems, rows = check_root(ROOT)

    for row in rows:
        status = "shipped" if row["shipped"] else f"below {MIN_COMPLETION_PERCENT}%"
        print(
            f"{row['code']:<8} {row['native_name']:<24} {row['translated']:>4}/{row['total']:<4} ({row['percent']:>3}%)  [{status}]"
        )

    if write_summary:
        summary_file = os.environ.get("GITHUB_STEP_SUMMARY")
        if summary_file:
            with open(summary_file, "a", encoding="utf-8") as handle:
                handle.write(format_markdown_table(rows))

    if problems:
        print("\nLocale check failed:", file=sys.stderr)
        for problem in problems:
            print(f"  - {problem}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
