import { createHash } from 'node:crypto'
import { readFileSync, writeFileSync, statSync } from 'node:fs'
import { execFileSync } from 'node:child_process'

const version = readFileSync('src-gpui/Cargo.toml', 'utf8').match(/^version = "(\d+\.\d+\.\d+)"\s*$/m)?.[1]
if (!version) throw Error('Ожидалась стабильная версия')
if (process.argv[2] === 'version') {
  console.log(version)
  process.exit(0)
}

const targets = {
  'windows-x86_64': 'YASSH-Client-windows-x64.exe',
  'darwin-aarch64': 'YASSH-Client-macos-arm64.app.tar.gz',
  'linux-x86_64': 'YASSH-Client-linux-amd64.AppImage',
  'linux-x86_64-deb': 'YASSH-Client-linux-amd64.deb',
  'linux-x86_64-rpm': 'YASSH-Client-linux-x86_64.rpm',
}
const files = Object.values(targets).map(name => 'release/' + name)
for (const path of [...files, 'release/YASSH-Client-macos-arm64.dmg']) {
  if (!statSync(path).size) throw Error('Пустой пакет ' + path)
}

const signer = 'installer/signer/target/release/yassh-sign'
if (process.argv[2] === 'sign') {
  execFileSync(signer, ['sign', version, ...files], { stdio: 'inherit' })
} else if (process.argv[2] !== 'verify') {
  throw Error('Ожидалась команда sign или verify')
}
execFileSync(signer, ['verify', version, ...files], { stdio: 'inherit' })
const platforms = {}
for (const [target, name] of Object.entries(targets)) {
  const path = 'release/' + name
  const bytes = readFileSync(path)
  platforms[target] = {
    signature: readFileSync(path + '.sig', 'utf8').trim(),
    url: 'https://github.com/megoRU/YetAnotherSSHClient/releases/download/' + version + '/' + name,
    size: bytes.length,
    sha256: createHash('sha256').update(bytes).digest('hex'),
  }
}
writeFileSync('release/latest.json', JSON.stringify({
  version, pub_date: new Date().toISOString(), platforms,
}, null, 2) + '\n')
