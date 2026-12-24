// Writes the Material Design icons the desktop app uses (react-icons/md) as
// SVG files under assets/icons, so the GPUI app draws the same glyphs.
//   node scripts/extract-icons.mjs [folder whose node_modules has react-icons]
// By default that is this repository, once `bun install` ran in it.
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(process.argv[2] ?? join(here, "..", ".."));
const out = join(here, "..", "assets", "icons");

// Asset file name -> react-icons export. Keep in sync with `MdIcon` in src/assets.rs.
const icons = {
  "account-circle": "MdAccountCircle",
  add: "MdAdd",
  archive: "MdArchive",
  "arrow-back": "MdArrowBack",
  check: "MdCheck",
  clear: "MdClear",
  close: "MdClose",
  computer: "MdComputer",
  delete: "MdDelete",
  description: "MdDescription",
  edit: "MdEdit",
  folder: "MdFolder",
  info: "MdInfo",
  minimize: "MdMinimize",
  notifications: "MdNotifications",
  refresh: "MdRefresh",
  remove: "MdRemove",
  search: "MdSearch",
  settings: "MdSettings",
  share: "MdShare",
  sync: "MdSync",
  // Search and mod pages
  "arrow-forward": "MdArrowForward",
  "chevron-left": "MdChevronLeft",
  download: "MdDownload",
  "expand-more": "MdExpandMore",
  extension: "MdExtension",
  "file-download": "MdFileDownload",
  "filter-alt": "MdFilterAlt",
  "first-page": "MdFirstPage",
  "grid-view": "MdGridView",
  "last-page": "MdLastPage",
  "open-in-new": "MdOpenInNew",
  "perm-identity": "MdPermIdentity",
  person: "MdPerson",
  update: "MdUpdate",
  "wb-sunny": "MdWbSunny",
  // Content, settings and account pages
  "content-copy": "MdContentCopy",
  "open-in-browser": "MdOpenInBrowser",
  cloud: "MdCloud",
  "cloud-done": "MdCloudDone",
  "person-add": "MdPersonAdd",
  // Mod uploads
  "cloud-upload": "MdCloudUpload",
  "info-outline": "MdInfoOutline",
  flag: "MdFlag",
  warning: "MdWarning",
  // Prism Launcher menu
  "view-list": "MdViewList",
  // Title bar
  "mark-email-read": "MdMarkEmailRead",
  "install-desktop": "MdInstallDesktop",
};

const source = readFileSync(join(root, "node_modules", "react-icons", "md", "index.mjs"), "utf8");

const toSvg = ({ tag, attr, child }) => {
  const attrs = Object.entries(attr)
    .map(([key, value]) => ` ${key}="${value}"`)
    .join("");
  const inner = child.map(toSvg).join("");
  return `<${tag}${attrs}${tag === "svg" ? ' xmlns="http://www.w3.org/2000/svg"' : ""}>${inner}</${tag}>`;
};

mkdirSync(out, { recursive: true });
for (const [file, name] of Object.entries(icons)) {
  const match = source.match(new RegExp(`export function ${name} \\(props\\) \\{\\s*return GenIcon\\((.*)\\)\\(props\\);`));
  if (!match) throw new Error(`${name} not found in react-icons/md`);
  writeFileSync(join(out, `${file}.svg`), toSvg(JSON.parse(match[1])) + "\n");
  console.log(`${file}.svg <- ${name}`);
}
