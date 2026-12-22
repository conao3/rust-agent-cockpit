#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";

const repoRoot = process.cwd();
const excludedPaths = new Set(["docs/design-pencil.pen"]);
const binaryExtensions = new Set([
  ".png",
  ".jpg",
  ".jpeg",
  ".gif",
  ".webp",
  ".ico",
  ".icns",
  ".woff",
  ".woff2",
  ".ttf",
  ".otf",
]);

const forbiddenChars = new Map([
  ["\u30fb", "U+30FB (KATAKANA MIDDLE DOT)"],
  ["\u00b7", "U+00B7 (MIDDLE DOT)"],
  ["\u2014", "U+2014 (EM DASH)"],
]);

const cliFiles = parseCliFiles(process.argv.slice(2));
const targetFiles = cliFiles.length > 0 ? cliFiles : listTrackedFiles(repoRoot);
const violations = [];
let scannedCount = 0;

for (const relativePath of targetFiles) {
  const normalized = relativePath.split(path.sep).join("/");
  if (excludedPaths.has(normalized)) {
    continue;
  }
  const ext = path.extname(normalized).toLowerCase();
  if (binaryExtensions.has(ext)) {
    continue;
  }
  const fullPath = path.resolve(repoRoot, relativePath);
  if (!fs.existsSync(fullPath) || !fs.statSync(fullPath).isFile()) {
    continue;
  }
  const buffer = fs.readFileSync(fullPath);
  if (buffer.includes(0)) {
    continue;
  }
  scannedCount += 1;
  const text = buffer.toString("utf8");
  const lines = text.split("\n");
  for (let lineIdx = 0; lineIdx < lines.length; lineIdx += 1) {
    const line = lines[lineIdx];
    let col = 0;
    for (const ch of line) {
      col += 1;
      const label = forbiddenChars.get(ch);
      if (label) {
        violations.push(`${normalized}:${lineIdx + 1}:${col} ${label}`);
      }
    }
  }
}

if (violations.length > 0) {
  console.error("Forbidden character check failed:");
  for (const violation of violations) {
    console.error(`- ${violation}`);
  }
  process.exit(1);
}

console.log(`Forbidden character check passed (${scannedCount} file(s)).`);

function parseCliFiles(args) {
  const files = [];
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === "--file" && i + 1 < args.length) {
      files.push(args[i + 1]);
      i += 1;
    }
  }
  return files;
}

function listTrackedFiles(cwd) {
  const output = execFileSync("git", ["ls-files", "-z"], {
    cwd,
    encoding: "utf8",
  });
  return output.split("\0").filter((entry) => entry.length > 0);
}
