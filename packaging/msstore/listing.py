#!/usr/bin/env python3
"""Updates Quadrant's page in the Microsoft Store, with a stable release or its pictures alone.

    listing.py check            whether the texts and pictures fit the Store
    listing.py submit <bundle>  fills in the draft that `msstore publish
                                --noCommit <bundle>` made, and submits it
    listing.py pictures         submits the pictures and their captions alone,
                                and waits until the Store has taken them

The texts are in listing.toml, "What's new" is this version's entry in the
metainfo file and the pictures are those in Screenshots/. All else of the
listing (price, logos, keywords, license) stays as the last submission had it.

msstore has no command for pictures, and the upload of a submission is one
ZIP, so this replaces the one msstore uploaded with one that has both.
API: https://learn.microsoft.com/windows/uwp/monetize/manage-app-submissions
"""

import base64
import http.client
import json
import os
import re
import struct
import sys
import tempfile
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
API = os.environ.get("MSSTORE_API", "https://manage.devcenter.microsoft.com")
LOGIN = os.environ.get("MSSTORE_LOGIN", "https://login.microsoftonline.com")
XML_LANG = "{http://www.w3.org/XML/1998/namespace}lang"

# The Store's limits, in characters.
NOTES_MAX = 1500
DESCRIPTION_MAX = 10_000
SHORT_DESCRIPTION_MAX = 1000
FEATURE_MAX, FEATURES_MAX = 200, 20
CAPTION_MAX, SCREENSHOTS_MAX = 200, 10


def version():
    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    return re.search(r'(?m)^version = "(.+)"', cargo)[1]


def notes(metainfo, version, language):
    """The entry of `version` as a list, in English where it isn't translated."""
    appstream = version.removesuffix("-stable").replace("-", "~", 1)
    release = metainfo.find(f"releases/release[@version='{appstream}']")
    if release is None:
        raise SystemExit(f"The metainfo file has no notes for {appstream}")
    by_language = {}
    for item in release.iter():
        if item.tag in ("p", "li"):
            by_language.setdefault(item.get(XML_LANG), []).append(" ".join("".join(item.itertext()).split()))
    english = by_language.get(None)
    if not english:
        raise SystemExit(f"The notes for {appstream} are empty")
    translated = by_language.get(language.split("-")[0], english)
    if len(translated) != len(english):
        raise SystemExit(f"The notes for {appstream} have {len(english)} points, but {len(translated)} in {language}")
    return translated


def whats_new(points, version):
    text = "\n".join(f"• {point}" for point in points)
    if len(text) <= NOTES_MAX:
        return text
    link = f"\n\nhttps://github.com/QuadrantMC/quadrant/releases/tag/v{version}"
    while len(text) + len(link) > NOTES_MAX:
        text = text.rpartition("\n")[0]
    return text + link


def read_listings():
    """What the Store will show, by language. Exits with every problem found."""
    texts = tomllib.loads((Path(__file__).parent / "listing.toml").read_text(encoding="utf-8"))
    metainfo = ET.parse(ROOT / "dev.mrquantumoff.mcmodpackmanager.metainfo.xml")
    pictures = sorted((ROOT / "Screenshots").glob("*.png"))
    problems = []

    def limit(what, text, longest):
        if not 0 < len(text) <= longest:
            problems.append(f"{what} has {len(text)} characters, not 1 to {longest}")

    if not 0 < len(pictures) <= SCREENSHOTS_MAX:
        problems.append(f"{len(pictures)} pictures, not 1 to {SCREENSHOTS_MAX}")
    for picture in pictures:
        width, height = struct.unpack(">II", picture.read_bytes()[16:24])
        if not (1366 <= width <= 3840 and 768 <= height <= 2160):
            problems.append(f"{picture.name} is {width}x{height}, not 1366x768 to 3840x2160")

    listings = {}
    for language, text in texts.items():
        description = text["description"].strip()
        limit(f"{language}: the description", description, DESCRIPTION_MAX)
        limit(f"{language}: the short description", text["short_description"], SHORT_DESCRIPTION_MAX)
        if len(text["features"]) > FEATURES_MAX:
            problems.append(f"{language}: more than {FEATURES_MAX} features")
        for feature in text["features"]:
            limit(f"{language}: the feature {feature!a}", feature, FEATURE_MAX)
        captions = text["screenshots"]
        if set(captions) != {picture.name for picture in pictures}:
            problems.append(f"{language}: the captions aren't for the pictures in Screenshots/")
        for name, caption in captions.items():
            limit(f"{language}: the caption of {name}", caption, CAPTION_MAX)
        listings[language] = {
            "texts": {
                "description": description,
                "shortDescription": text["short_description"],
                "features": text["features"],
                "releaseNotes": whats_new(notes(metainfo, version(), language), version()),
            },
            "screenshots": [(ROOT / "Screenshots" / name, caption) for name, caption in captions.items()],
        }
    if problems:
        raise SystemExit("\n".join(problems))
    return listings


def fill_in(submission, listings, texts=True):
    """Puts the listings into the submission, or only their pictures. Returns the pictures to upload, by their name in the ZIP."""
    there = {language.lower(): listing["baseListing"] for language, listing in submission["listings"].items()}
    if set(there) != set(listings):
        raise SystemExit(f"The Store has listings in {sorted(there)}, listing.toml in {sorted(listings)}")
    uploads = {}
    for language, listing in listings.items():
        base = there[language]
        if texts:
            base.update(listing["texts"])
        # A picture that was never uploaded can only be left out.
        images = [image for image in base.get("images") or [] if image["fileStatus"] != "PendingUpload"]
        for image in images:
            if image["imageType"] == "Screenshot":
                image["fileStatus"] = "PendingDelete"
        for picture, caption in listing["screenshots"]:
            name = f"{language}-{picture.name}"
            uploads[name] = picture
            images.append(
                {"fileName": name, "fileStatus": "PendingUpload", "description": caption, "imageType": "Screenshot"}
            )
        base["images"] = images
    return uploads


def request(method, url, body=None, headers={}, tries=4):
    """Sends it, again after a hiccup of the server. The errors name no address, since the upload's is a secret."""
    for left in reversed(range(tries)):
        try:
            sent = urllib.request.Request(url, data=body, headers=headers, method=method)
            with urllib.request.urlopen(sent, timeout=300) as answer:
                return answer.read()
        except urllib.error.HTTPError as error:
            if error.code < 500 and error.code != 429 or not left:
                raise SystemExit(f"{method} failed with {error.code}: {error.read().decode(errors='replace')}")
        except (OSError, http.client.HTTPException) as error:
            if not left:
                raise SystemExit(f"{method} failed: {error}")
        time.sleep(10)


def upload(url, file):
    """In blocks, since the address may be of an API version that takes no more than 64 MB at once."""
    url = url.replace("+", "%2B")
    blocks = []
    while block := file.read(4 * 1024 * 1024):
        blocks.append(base64.b64encode(f"{len(blocks):06}".encode()).decode())
        request("PUT", f"{url}&comp=block&blockid={urllib.parse.quote(blocks[-1], safe='')}", block)
    listed = "".join(f"<Latest>{block}</Latest>" for block in blocks)
    request("PUT", f"{url}&comp=blocklist", f"<BlockList>{listed}</BlockList>".encode())


def sign_in():
    """The address of the app, and the headers of every request to it."""
    form = {
        "grant_type": "client_credentials",
        "client_id": os.environ["AZURE_AD_APPLICATION_CLIENT_ID"],
        "client_secret": os.environ["AZURE_AD_APPLICATION_SECRET"],
        "resource": "https://manage.devcenter.microsoft.com",
    }
    login = f"{LOGIN}/{os.environ['AZURE_AD_TENANT_ID']}/oauth2/token"
    token = json.loads(request("POST", login, urllib.parse.urlencode(form).encode()))["access_token"]
    headers = {"Authorization": f"Bearer {token}", "Content-Type": "application/json"}
    return f"{API}/v1.0/my/applications/{os.environ['MSSTORE_PRODUCT_ID']}", headers


def send(address, headers, submission, files):
    """Saves the submission and uploads its files, by their name in the ZIP."""
    request("PUT", address, json.dumps(submission).encode(), headers)
    with tempfile.TemporaryFile() as archive:
        with zipfile.ZipFile(archive, "w") as packed:
            for name, path in files.items():
                packed.write(path, name)
        archive.seek(0)
        upload(submission["fileUploadUrl"], archive)


def commit(address, headers):
    # Not sent again: the first may have arrived, and then a second is refused.
    request("POST", f"{address}/commit", b"", headers, tries=1)


def submit(bundle):
    listings = read_listings()
    address, headers = sign_in()
    draft = json.loads(request("GET", address, headers=headers)).get("pendingApplicationSubmission")
    if not draft:
        raise SystemExit("The app has no draft. `msstore publish --noCommit` makes it")
    address += f"/submissions/{draft['id']}"
    submission = json.loads(request("GET", address, headers=headers))
    waiting = [p["fileName"] for p in submission["applicationPackages"] if p["fileStatus"] == "PendingUpload"]
    if waiting != [bundle.name]:
        raise SystemExit(f"The draft waits for {waiting}, not for {bundle.name}")

    send(address, headers, submission, {bundle.name: bundle} | fill_in(submission, listings))
    commit(address, headers)
    print(f"Submitted {bundle.name} with the listings in {', '.join(listings)}")


def submit_pictures():
    listings = read_listings()
    address, headers = sign_in()
    if json.loads(request("GET", address, headers=headers)).get("pendingApplicationSubmission"):
        raise SystemExit("The Store still has a draft or reviews a submission. Try again once that is published")
    # A copy of the published one. Not sent again, or the first may be in the way.
    submission = json.loads(request("POST", f"{address}/submissions", b"", headers, tries=1))
    address += f"/submissions/{submission['id']}"
    try:
        send(address, headers, submission, fill_in(submission, listings, texts=False))
    except BaseException:
        # Left there, it would be in the way of the next one.
        request("DELETE", address, headers=headers)
        raise
    commit(address, headers)
    wait(address, headers)
    print(f"Submitted the pictures in {', '.join(listings)}")


def wait(address, headers):
    """Until the Store has looked through what was committed, which takes minutes. Its review comes after that."""
    for _ in range(60):
        answer = json.loads(request("GET", f"{address}/status", headers=headers))
        if answer["status"] == "CommitFailed":
            raise SystemExit(f"The Store refused it: {json.dumps(answer.get('statusDetails'))}")
        if answer["status"] != "CommitStarted":
            return
        time.sleep(30)
    raise SystemExit("The Store hasn't taken it within half an hour. Partner Center shows how it goes on")


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["check"]:
            read_listings()
        case ["submit", bundle]:
            submit(Path(bundle))
        case ["pictures"]:
            submit_pictures()
        case _:
            raise SystemExit(__doc__)
