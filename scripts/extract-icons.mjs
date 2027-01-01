// Writes the Material Design icons the app draws (react-icons/md) as SVG files
// under assets/icons. It takes the folder whose node_modules has react-icons:
//   npm install --prefix <folder> react-icons@5.7.0
//   node scripts/extract-icons.mjs <folder>
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
if (!process.argv[2]) throw new Error("usage: node scripts/extract-icons.mjs <folder whose node_modules has react-icons>");
const root = resolve(process.argv[2]);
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
  "smart-toy": "MdSmartToy",
  share: "MdShare",
  sync: "MdSync",
  // Resource packs, and what was recently deleted
  lock: "MdLock",
  "lock-open": "MdLockOpen",
  "power-settings-new": "MdPowerSettingsNew",
  image: "MdImage",
  public: "MdPublic",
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
  // What the user likes, and what they wrote down
  favorite: "MdFavorite",
  "favorite-border": "MdFavoriteBorder",
  label: "MdLabel",
  // Content, settings and account pages
  "content-copy": "MdContentCopy",
  "open-in-browser": "MdOpenInBrowser",
  cloud: "MdCloud",
  "cloud-done": "MdCloudDone",
  "person-add": "MdPersonAdd",
  // Friends
  block: "MdBlock",
  group: "MdGroup",
  "person-remove": "MdPersonRemove",
  // Mod uploads
  "cloud-upload": "MdCloudUpload",
  "info-outline": "MdInfoOutline",
  flag: "MdFlag",
  warning: "MdWarning",
  // Modpack menus
  "more-horiz": "MdMoreHoriz",
  // Prism Launcher menu
  "view-list": "MdViewList",
  // A modpack's mods
  history: "MdHistory",
  lock: "MdLock",
  science: "MdScience",
  // Instances
  "sports-esports": "MdSportsEsports",
  "play-arrow": "MdPlayArrow",
  stop: "MdStop",
  build: "MdBuild",
  "cloud-off": "MdCloudOff",
  dns: "MdDns",
  "fiber-manual-record": "MdFiberManualRecord",
  "push-pin": "MdPushPin",
  "outline-push-pin": "MdOutlinePushPin",
  speed: "MdSpeed",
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
