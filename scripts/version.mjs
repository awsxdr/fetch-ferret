// Keeps the app's version in one place's worth of effort.
//
//   node scripts/version.mjs                 show the versions
//   node scripts/version.mjs 0.2.0           set the version everywhere
//   node scripts/version.mjs --check v0.2.0  fail unless everything matches (used by the release workflow)
//
// The version lives in the workspace Cargo.toml, which Tauri uses for the installers' names, and
// in package.json. Cargo.lock and package-lock.json follow.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const root = path.join(import.meta.dirname, "..");
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");
const write = (file, text) => fs.writeFileSync(path.join(root, file), text);

const cargo = () => /^version = "([^"]+)"/m.exec(read("Cargo.toml"))?.[1];
const pkg = () => JSON.parse(read("package.json")).version;
const lock = () => JSON.parse(read("package-lock.json")).packages[""].version;

function show() {
  const versions = { "Cargo.toml": cargo(), "package.json": pkg(), "package-lock.json": lock() };
  for (const [file, version] of Object.entries(versions))
    console.log(`${file.padEnd(20)} ${version}`);
  return versions;
}

const [arg, tag] = process.argv.slice(2);

if (arg === "--check") {
  const wanted = (tag ?? "").replace(/^v/, "");
  const versions = show();
  const wrong = Object.entries(versions).filter(([, v]) => v !== wanted);
  if (!wanted || wrong.length) {
    console.error(
      `\nThe tag is ${tag}, so these should all be ${wanted || "set"}: ${wrong.map(([f]) => f).join(", ")}`,
    );
    console.error("Run: node scripts/version.mjs " + (wanted || "<version>"));
    process.exit(1);
  }
  console.log(`\nAll match ${tag}.`);
} else if (arg) {
  const version = arg.replace(/^v/, "");
  if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
    console.error(`"${arg}" isn't a version like 1.2.3`);
    process.exit(1);
  }
  write("Cargo.toml", read("Cargo.toml").replace(/^version = "[^"]+"/m, `version = "${version}"`));
  const json = (file, edit) => {
    const data = JSON.parse(read(file));
    edit(data);
    write(file, JSON.stringify(data, null, 2) + "\n");
  };
  json("package.json", (d) => (d.version = version));
  json("package-lock.json", (d) => {
    d.version = version;
    d.packages[""].version = version;
  });
  // Brings Cargo.lock's entries for our own crates up to date, without needing the network.
  execFileSync("cargo", ["update", "--workspace", "--offline"], { cwd: root, stdio: "ignore" });
  show();
  console.log(
    "\nCommit that, then tag it:  git tag v" + version + "  &&  git push origin v" + version,
  );
} else {
  show();
}
