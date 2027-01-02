#!/usr/bin/env python3
"""Unit tests for scripts/check-locales.py."""

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "check-locales.py"
SPEC = importlib.util.spec_from_file_location("check_locales", SCRIPT)
MOD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MOD)


def make_fixture(root: Path, *, catalog=None, en=None, extra_locales=None, crowdin=None):
    locales = root / "locales"
    locales.mkdir(parents=True, exist_ok=True)
    if catalog is None:
        catalog = [
            {"code": "en", "nativeName": "English", "plural": "one_other"},
            {"code": "de", "nativeName": "Deutsch", "plural": "one_other"},
            {"code": "pl", "nativeName": "Polski", "plural": "polish"},
        ]
    (locales / "languages.json").write_text(json.dumps(catalog), encoding="utf-8")
    if en is None:
        en = {
            "hello": "Hello {{name}}",
            "items_one": "{{count}} item",
            "items_other": "{{count}} items",
        }
    (locales / "en.json").write_text(json.dumps(en), encoding="utf-8")
    for code, data in (extra_locales or {}).items():
        (locales / f"{code}.json").write_text(json.dumps(data), encoding="utf-8")
    if crowdin is None:
        crowdin = (
            "files:\n"
            "  - source: /locales/en.json\n"
            "    translation: /locales/%two_letters_code%.json\n"
            "    type: i18next_json\n"
            "    languages_mapping:\n"
            "      two_letters_code:\n"
            "        pl: pl\n"
        )
    (root / "crowdin.yml").write_text(crowdin, encoding="utf-8")


class CheckLocalesTests(unittest.TestCase):
    def test_valid_partial_and_plural_translations_pass(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_fixture(
                root,
                extra_locales={
                    "de": {"hello": "Hallo {{name}}"},
                    "pl": {
                        "hello": "Cześć {{name}}",
                        "items_one": "{{count}} element",
                        "items_few": "{{count}} elementy",
                        "items_many": "{{count}} elementów",
                    },
                },
            )
            problems, rows = MOD.check_root(root)
            self.assertEqual(problems, [])
            by_code = {r["code"]: r for r in rows}
            self.assertEqual(by_code["de"]["percent"], 50)
            self.assertFalse(by_code["de"]["shipped"])
            self.assertEqual(by_code["pl"]["percent"], 100)
            self.assertTrue(by_code["pl"]["shipped"])

    def test_refuses_the_english_keys_crowdin_drops(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_fixture(
                root,
                en={
                    "items": "Items",
                    "items_zero": "No items",
                    "items_other": "{{count}} items",
                },
            )
            problems, _ = MOD.check_root(root)
            self.assertEqual(len(problems), 2, problems)

    def test_catches_placeholder_mismatch_and_unknown_key(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_fixture(
                root,
                extra_locales={
                    "de": {
                        "hello": "Hallo {{wrong}}",
                        "madeUp": "Oops",
                    }
                },
            )
            problems, _ = MOD.check_root(root)
            self.assertTrue(any("placeholders" in p for p in problems), problems)
            self.assertTrue(any("unknown key" in p for p in problems), problems)

    def test_catches_unclosed_placeholder_and_unlisted_language(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_fixture(
                root,
                extra_locales={
                    "de": {"hello": "Hallo {{name"},
                    "xx": {"hello": "Hi {{name}}"},
                },
            )
            problems, _ = MOD.check_root(root)
            self.assertTrue(any("unclosed placeholder" in p for p in problems), problems)
            self.assertTrue(any("not listed" in p for p in problems), problems)

    def test_catches_unmapped_crowdin_code(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_fixture(
                root,
                crowdin=(
                    "files:\n"
                    "  - source: /locales/en.json\n"
                    "    type: i18next_json\n"
                    "    languages_mapping:\n"
                    "      two_letters_code:\n"
                    "        fr-FR: fr-CA\n"
                ),
            )
            problems, _ = MOD.check_root(root)
            self.assertTrue(any("fr-CA" in p for p in problems), problems)

    def test_slavic_one_may_include_count_when_english_one_omits_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_fixture(
                root,
                en={
                    "failed_one": "Failed {{name}}",
                    "failed_other": "Failed {{count}} ({{name}})",
                },
                extra_locales={
                    "pl": {
                        "failed_one": "Nie udało się {{count}} ({{name}})",
                        "failed_few": "Nie udało się {{count}} ({{name}})",
                        "failed_many": "Nie udało się {{count}} ({{name}})",
                    }
                },
            )
            problems, _ = MOD.check_root(root)
            self.assertEqual(problems, [])

    def test_empty_strings_count_as_untranslated_in_community_locales(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_fixture(
                root,
                extra_locales={
                    "de": {
                        "hello": "Hallo {{name}}",
                        "items_one": "",
                        "items_other": "",
                    }
                },
            )
            problems, rows = MOD.check_root(root)
            self.assertEqual(problems, [])
            by_code = {r["code"]: r for r in rows}
            self.assertEqual(by_code["de"]["percent"], 50)
            self.assertFalse(by_code["de"]["shipped"])

    def test_catches_mutually_exclusive_crowdin_skip_flags(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_fixture(
                root,
                crowdin=(
                    "files:\n"
                    "  - source: /locales/en.json\n"
                    "    type: i18next_json\n"
                    "    skip_untranslated_strings: true\n"
                    "    skip_untranslated_files: true\n"
                ),
            )
            problems, _ = MOD.check_root(root)
            self.assertTrue(any("mutually exclusive" in p for p in problems), problems)

    def test_repo_locales_pass(self):
        problems, rows = MOD.check_root(MOD.ROOT)
        self.assertEqual(problems, [])
        codes = [r["code"] for r in rows]
        self.assertIn("en", codes)
        self.assertIn("uk", codes)
        self.assertIn("tr", codes)


if __name__ == "__main__":
    unittest.main()
