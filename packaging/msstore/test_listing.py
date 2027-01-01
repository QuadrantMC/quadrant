"""Submits to a Store made up here. Run it: python3 packaging/msstore/test_listing.py"""

import io
import json
import os
import re
import tempfile
import threading
import unittest
import urllib.parse
import xml.etree.ElementTree as ET
import zipfile
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

import listing

APP = "/v1.0/my/applications/APP"


def listed(language):
    return {
        "baseListing": {
            "description": "old",
            "keywords": ["kept"],
            "images": [
                {"fileName": "old.png", "fileStatus": "Uploaded", "id": "1", "imageType": "Screenshot"},
                {"fileName": "logo.png", "fileStatus": "Uploaded", "id": "2", "imageType": "Icon"},
            ],
        },
        "platformOverrides": {},
    }


class Store(BaseHTTPRequestHandler):
    def answer(self, body=None, status=200):
        self.send_response(status)
        self.end_headers()
        if body is not None:
            self.wfile.write(json.dumps(body).encode())

    def body(self):
        return self.rfile.read(int(self.headers.get("Content-Length") or 0))

    def do_GET(self):
        if self.server.hiccups:
            self.server.hiccups -= 1
            return self.answer(status=503)
        assert self.headers["Authorization"] == "Bearer token"
        if self.path == APP:
            return self.answer({"pendingApplicationSubmission": self.server.draft})
        if self.path.endswith("/status"):
            return self.answer({"status": self.server.statuses.pop(0), "statusDetails": {"errors": ["bad"]}})
        self.answer(self.server.submission)

    def do_POST(self):
        self.body()
        self.server.calls.append("login" if "oauth2" in self.path else self.path)
        if self.path == f"{APP}/submissions":
            return self.answer(self.server.submission | {"id": "8"})
        self.answer({"access_token": "token", "status": "CommitStarted"})

    def do_DELETE(self):
        self.server.calls.append("delete")
        self.answer(status=204)

    def do_PUT(self):
        body = self.body()
        query = urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query)
        if self.server.refuses:
            return self.answer(status=400)
        if "comp" not in query:
            self.server.calls.append("update")
            self.server.submission = json.loads(body)
        elif query["comp"] == ["block"]:
            self.server.blocks[query["blockid"][0]] = body
        else:
            self.server.calls.append("upload")
            self.server.signature = query["sig"]
            names = re.findall("<Latest>(.+?)</Latest>", body.decode())
            self.server.uploaded = b"".join(self.server.blocks[name] for name in names)
        self.answer({})

    def log_message(self, *_):
        pass


class Submitting(unittest.TestCase):
    def setUp(self):
        self.store = HTTPServer(("127.0.0.1", 0), Store)
        self.addCleanup(self.store.server_close)
        here = f"http://127.0.0.1:{self.store.server_port}"
        self.store.calls, self.store.blocks, self.store.hiccups = [], {}, 0
        self.store.draft, self.store.statuses, self.store.refuses = {"id": "7"}, [], False
        self.store.submission = {
            "pricing": {"priceId": "Free"},
            "fileUploadUrl": f"{here}/blob?sig=a+b",
            "applicationPackages": [
                {"fileName": "old.msixbundle", "fileStatus": "PendingDelete"},
                {"fileName": "new.msixbundle", "fileStatus": "PendingUpload"},
            ],
            "listings": {language: listed(language) for language in ("en-us", "uk-ua", "tr-tr")},
        }
        threading.Thread(target=self.store.serve_forever, daemon=True).start()
        self.addCleanup(self.store.shutdown)
        listing.API = listing.LOGIN = here
        listing.time.sleep = lambda _: None
        for name in ("AZURE_AD_TENANT_ID", "AZURE_AD_APPLICATION_CLIENT_ID", "AZURE_AD_APPLICATION_SECRET"):
            os.environ[name] = "x"
        os.environ["MSSTORE_PRODUCT_ID"] = "APP"
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.bundle = Path(folder.name) / "new.msixbundle"
        self.bundle.write_bytes(os.urandom(9 * 1024 * 1024))

    def test_sends_the_package_with_the_texts_and_pictures(self):
        self.store.hiccups = 2
        listing.submit(self.bundle)
        self.assertEqual(self.store.calls, ["login", "update", "upload", f"{APP}/submissions/7/commit"])
        self.assertEqual(self.store.signature, ["a+b"])
        sent = self.store.submission
        self.assertEqual(sent["pricing"], {"priceId": "Free"})
        uploaded = zipfile.ZipFile(io.BytesIO(self.store.uploaded))
        self.assertEqual(uploaded.read("new.msixbundle"), self.bundle.read_bytes())
        named = {"new.msixbundle"}
        for language in ("en-us", "uk-ua", "tr-tr"):
            base = sent["listings"][language]["baseListing"]
            self.assertIn("Quadrant", base["description"])
            self.assertEqual(base["keywords"], ["kept"])
            self.assertTrue(base["releaseNotes"].startswith("• "))
            old, logo, *new = base["images"]
            self.assertEqual((old["fileStatus"], logo["fileStatus"]), ("PendingDelete", "Uploaded"))
            self.assertEqual(len(new), len(list((listing.ROOT / "Screenshots").glob("*.png"))))
            named |= {image["fileName"] for image in new}
        self.assertEqual(set(uploaded.namelist()), named)

    def test_sends_nothing_when_the_draft_is_of_another_package(self):
        self.store.submission["applicationPackages"][1]["fileName"] = "other.msixbundle"
        with self.assertRaises(SystemExit):
            listing.submit(self.bundle)
        self.assertEqual(self.store.calls, ["login"])

    def test_sends_nothing_when_the_store_has_another_language(self):
        self.store.submission["listings"]["de-de"] = listed("de-de")
        with self.assertRaises(SystemExit):
            listing.submit(self.bundle)
        self.assertEqual(self.store.calls, ["login"])

    def test_sends_the_pictures_alone(self):
        self.store.draft = None
        self.store.statuses = ["CommitStarted", "PreProcessing"]
        self.store.submission["applicationPackages"] = [{"fileName": "old.msixbundle", "fileStatus": "Uploaded"}]
        listing.submit_pictures()
        self.assertEqual(
            self.store.calls,
            ["login", f"{APP}/submissions", "update", "upload", f"{APP}/submissions/8/commit"],
        )
        sent = self.store.submission
        self.assertEqual(sent["applicationPackages"], [{"fileName": "old.msixbundle", "fileStatus": "Uploaded"}])
        named = set()
        for language in ("en-us", "uk-ua", "tr-tr"):
            base = sent["listings"][language]["baseListing"]
            self.assertEqual(base["description"], "old")
            self.assertNotIn("releaseNotes", base)
            self.assertEqual(base["images"][0]["fileStatus"], "PendingDelete")
            named |= {image["fileName"] for image in base["images"][2:]}
        self.assertEqual(set(zipfile.ZipFile(io.BytesIO(self.store.uploaded)).namelist()), named)

    def test_leaves_a_submission_under_way_alone(self):
        with self.assertRaises(SystemExit):
            listing.submit_pictures()
        self.assertEqual(self.store.calls, ["login"])

    def test_takes_its_draft_back_when_the_store_refuses_it(self):
        self.store.draft, self.store.refuses = None, True
        with self.assertRaises(SystemExit):
            listing.submit_pictures()
        self.assertEqual(self.store.calls, ["login", f"{APP}/submissions", "delete"])

    def test_says_when_the_store_finds_fault_with_the_pictures(self):
        self.store.draft, self.store.statuses = None, ["CommitStarted", "CommitFailed"]
        with self.assertRaisesRegex(SystemExit, "bad"):
            listing.submit_pictures()


class WhatsNew(unittest.TestCase):
    def notes(self, entry, language):
        metainfo = ET.ElementTree(
            ET.fromstring(f"<c><releases><release version='27.2.0'>{entry}</release></releases></c>")
        )
        return listing.notes(metainfo, "27.2.0-stable", language)

    def test_is_english_until_it_is_translated(self):
        entry = "<description><p>One\n  two</p><p xml:lang='uk'>Один</p></description>"
        self.assertEqual(self.notes(entry, "tr-tr"), ["One two"])
        self.assertEqual(self.notes(entry, "uk-ua"), ["Один"])

    def test_refuses_half_a_translation(self):
        with self.assertRaises(SystemExit):
            self.notes("<p>One</p><p>Two</p><p xml:lang='uk'>Один</p>", "uk-ua")

    def test_gives_way_to_a_link_when_it_is_too_long(self):
        text = listing.whats_new([f"{n} " + "x" * 200 for n in range(20)], "27.2.0-stable")
        self.assertLessEqual(len(text), listing.NOTES_MAX)
        self.assertTrue(text.startswith("• 0 x"))
        self.assertTrue(text.endswith("x\n\nhttps://github.com/QuadrantMC/quadrant/releases/tag/v27.2.0-stable"))


if __name__ == "__main__":
    unittest.main()
