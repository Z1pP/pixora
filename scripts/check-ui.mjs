#!/usr/bin/env node
// Dependency-free SPA asset checks: HTML shell references, script order,
// JavaScript syntax (via node:vm), CSS brace balance and offline-safety rules.
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const srcDir = join(root, 'crates', 'pixora-desktop', 'src');
const failures = [];
const fail = (message) => failures.push(message);

function read(name) {
  return readFileSync(join(srcDir, name), 'utf8');
}

const html = read('app.html');
const cssLinks = [...html.matchAll(/<link\b[^>]*\brel="stylesheet"[^>]*\bhref="([^"]+)"[^>]*>/g)].map(
  (match) => match[1],
);
const scripts = [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"[^>]*><\/script>/g)].map(
  (match) => match[1],
);

if (cssLinks.length !== 1 || cssLinks[0] !== '/app.css') {
  fail(`app.html must link exactly /app.css (found: ${cssLinks.join(', ') || 'none'})`);
}
if (scripts.length === 0) {
  fail('app.html references no external SPA scripts');
}
if (/<style[\s>]/i.test(html)) {
  fail('app.html must not contain inline <style> blocks');
}
if (/<script(?![^>]*\bsrc=)[^>]*>/i.test(html)) {
  fail('app.html must not contain inline <script> blocks');
}
if (/(?:src|href)="(?:https?:)?\/\//i.test(html)) {
  fail('app.html must not reference remote (http/https/protocol-relative) assets');
}
if (/(?:src|href)="data:text\/html/i.test(html)) {
  fail('app.html must not embed data:text/html assets');
}

const referencedFiles = scripts.map((route) => route.replace(/^\//, ''));
const presentScripts = readdirSync(srcDir)
  .filter((name) => /^app-.*\.js$/.test(name))
  .sort();
for (const route of scripts) {
  if (!route.startsWith('/') || route.includes('..')) {
    fail(`invalid script route ${route}`);
  }
  if (!presentScripts.includes(route.replace(/^\//, ''))) {
    fail(`script referenced in app.html is missing: ${route}`);
  }
}
for (const name of presentScripts) {
  if (!referencedFiles.includes(name)) {
    fail(`embedded script is not referenced by app.html: ${name}`);
  }
}
const uniqueScripts = new Set(scripts);
if (uniqueScripts.size !== scripts.length) {
  fail('app.html references duplicate script routes');
}

// Verify web.rs embeds and serves the same scripts in the same order.
const webRs = read('web.rs');
const scriptConstMatch = webRs.match(/pub const APP_SCRIPTS:[^=]*=\s*&\[([\s\S]*?)\n\];/);
if (!scriptConstMatch) {
  fail('web.rs APP_SCRIPTS constant not found');
} else {
  const entries = [
    ...scriptConstMatch[1].matchAll(/\("([^"]+)",\s*include_str!\("([^"]+)"\)\)/g),
  ].map((match) => ({ route: match[1], file: match[2] }));
  if (entries.length !== scripts.length) {
    fail(`web.rs APP_SCRIPTS has ${entries.length} entries, app.html has ${scripts.length}`);
  }
  for (let i = 0; i < Math.min(entries.length, scripts.length); i += 1) {
    if (entries[i].route !== scripts[i] || entries[i].file !== referencedFiles[i]) {
      fail(
        `web.rs/app.html mismatch at index ${i}: web.rs=${entries[i].route} (${entries[i].file}), app.html=${scripts[i]}`,
      );
    }
  }
}

let totalJsBytes = 0;
for (const script of scripts) {
  const file = script.replace(/^\//, '');
  const source = read(file);
  totalJsBytes += Buffer.byteLength(source);
  try {
    new vm.Script(source, { filename: file });
  } catch (error) {
    fail(`JavaScript syntax error in ${file}: ${error.message}`);
  }
  if (/\bhttps?:\/\//i.test(source)) {
    fail(`${file} references a remote URL`);
  }
  if (/\beval\s*\(|\bnew Function\b/.test(source)) {
    fail(`${file} uses dynamic code evaluation`);
  }
}

const css = read('app.css');
const openBraces = (css.match(/{/g) || []).length;
const closeBraces = (css.match(/}/g) || []).length;
if (openBraces !== closeBraces) {
  fail(`app.css brace mismatch: ${openBraces} '{' vs ${closeBraces} '}'`);
}
if (/@import\b/i.test(css) || /url\(\s*['"]?https?:/i.test(css)) {
  fail('app.css must not import remote stylesheets or URLs');
}
if (/<style[\s>]/i.test(css)) {
  fail('app.css contains unexpected HTML');
}

if (failures.length > 0) {
  for (const message of failures) {
    console.error(`check-ui: ${message}`);
  }
  process.exit(1);
}
console.log(
  `UI assets OK: ${scripts.length} scripts (${totalJsBytes} bytes), app.css (${Buffer.byteLength(css)} bytes), shell ${Buffer.byteLength(html)} bytes.`,
);
