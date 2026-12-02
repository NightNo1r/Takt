// Bundle attribution from the locked frontend and native dependency graphs.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const sections = ['Takt incorporates Untask at 5564911474759563513307cef9b94f7c595d3631. Its MIT notice is in the accompanying LICENSE.'];
const texts = new Map();
const noticeName = /^(licen[cs]es?|notices?|ofl|copying|copyright)([-. _].*)?$/i;

function addPackage(name, directory, authors, declaredLicense) {
  const matches = readdirSync(directory, { withFileTypes: true })
    .filter(file => noticeName.test(file.name))
    .flatMap(file => {
      const path = join(directory, file.name);
      if (file.isFile()) { return [path]; }
      if (!file.isDirectory()) { return []; }
      return readdirSync(path, { withFileTypes: true })
        .filter(child => child.isFile()).map(child => join(path, child.name));
    });
  if (declaredLicense && !matches.includes(declaredLicense)) { matches.push(declaredLicense); }

  // Identical license texts are shared, while each package keeps its own notices.
  const refs = new Set();
  for (const file of matches.sort()) {
    const notice = readFileSync(file, 'utf8').trim();
    if (!texts.has(notice)) { texts.set(notice, texts.size + 1); }
    refs.add(texts.get(notice));
  }
  sections.push([name, authors, refs.size ? 'Notices ' + [...refs].join(', ') : ''].filter(Boolean).join('\n'));
}

const lock = JSON.parse(readFileSync('package-lock.json', 'utf8'));
for (const [dir, entry] of Object.entries(lock.packages)) {
  if (!dir || entry.dev || !existsSync(join(dir, 'package.json'))) { continue; }
  const pkg = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  addPackage(pkg.name + ' ' + pkg.version + ' (' + (pkg.license ?? 'see notice') + ')', dir,
    typeof pkg.author === 'string' ? pkg.author : pkg.author?.name);
}

const host = /^host: (.+)$/m.exec(execFileSync('rustc', ['-vV'], { encoding: 'utf8' }))[1];
const metadata = JSON.parse(execFileSync('cargo', [
  'metadata', '--locked', '--manifest-path', 'src-tauri/Cargo.toml',
  '--format-version', '1', '--filter-platform', host,
], { encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 }));
for (const pkg of metadata.packages) {
  if (!pkg.source) { continue; }
  const dir = dirname(pkg.manifest_path);
  addPackage(pkg.name + ' ' + pkg.version + ' (' + (pkg.license ?? 'see notice') + ')', dir,
    pkg.authors.join(', '), pkg.license_file && join(dir, pkg.license_file));
}

for (const [notice, id] of texts) {
  sections.push('Notice ' + id + '\n' + notice);
}
writeFileSync('THIRD-PARTY-NOTICES.txt', sections.join('\n\n') + '\n');
