// Извлекаем только декларативные данные. Обработчики Svelte остаются в старом клиенте.
import { readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parse } from 'svelte/compiler'
import ts from 'typescript'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const read = file => readFileSync(join(root, file), 'utf8')
const source = 'src/components/views/'
function importTypeScript(file) {
  const { outputText } = ts.transpileModule(read(file), {
    compilerOptions: { target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext },
  })
  return import('data:text/javascript;base64,' + Buffer.from(outputText).toString('base64'))
}
const { translations } = await importTypeScript('src/utils/translations.ts')

function flatten(object, prefix = '') {
  return Object.entries(object).flatMap(([key, value]) => typeof value === 'string'
    ? [[prefix + key, value]]
    : flatten(value, prefix + key + '.'))
}

const locales = Object.fromEntries(Object.entries(translations).map(([name, data]) =>
  [name, Object.fromEntries(flatten(data))]))
function checkKey(key) {
  for (const name of ['ru', 'en']) {
    if (!locales[name][key]) throw Error(name + ' — нет перевода ' + key)
  }
  return key
}

function theme(file) {
  const css = read('src/styles/' + file)
  const name = css.match(/\[data-theme='([^']+)'\]/)[1]
  function color(key, alpha = false) {
    const value = css.match(new RegExp('--' + key + ':\\s*([^;]+);'))[1]
    if (/^#[0-9a-f]{6}$/i.test(value)) return parseInt(value.slice(1) + (alpha ? 'ff' : ''), 16)
    const [, r, g, b, a] = value.match(/^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/)
    if (alpha) return [r, g, b, Math.round(a * 255)].reduce((n, c) => n * 256 + Number(c), 0)
    const base = color('surface')
    return [r, g, b].reduce((n, c, i) =>
      n * 256 + Math.round(c * a + ((base >> (16 - 8 * i)) & 255) * (1 - a)), 0)
  }
  return { name, background: color('background'), surface: color('surface'), text: color('text-primary'),
    muted: color('text-secondary'), accent: color('accent'), hover: color('hover-surface'), border: color('border', true) }
}

function* elements(node) {
  if (!node || typeof node !== 'object') return
  if (node.type === 'RegularElement') yield node
  for (const child of Object.values(node)) yield* elements(child)
}

function classes(node) {
  return node.attributes.find(a => a.name === 'class')?.value?.[0]?.data?.split(/\s+/) ?? []
}

function section(id, title, icon) {
  const normalize = s => s.replaceAll('-', '').toLowerCase()
  const file = readdirSync(join(root, source, 'settings')).find(f => normalize(f) === normalize(id + 'Section.svelte'))
  if (!file) throw Error('Нет раздела ' + id)
  const text = read(source + 'settings/' + file)
  const nodes = [...elements(parse(text, { modern: true }).fragment)]
  const slice = n => text.slice(n.start, n.end)
  const keyOf = n => n && slice(n).match(/\bt\(\s*'([^']+)'/u)?.[1]
  const subtitle = keyOf(nodes.find(n => classes(n).includes('settings-section-subtitle')))
  const heading = keyOf(nodes.find(n => classes(n).includes('settings-section-title'))) ?? title
  const rows = []
  for (const row of nodes.filter(n => classes(n).includes('settings-row'))) {
    const children = [...elements(row.fragment)]
    const label = keyOf(children.find(n => n.name === 'label' || n.name === 'h3' || classes(n).includes('settings-label')))
    if (!label) continue
    const hint = keyOf(children.find(n => classes(n).includes('settings-description')))
    const field = slice(row).match(/handleUpdate\(\s*'(\w+)'/)?.[1]
    rows.push({ label: checkKey(label), hint: hint?.endsWith('Desc') || hint === 'settings.regenerateKeyWarning' ? checkKey(hint) : null, field })
  }
  if (id === 'shortcuts') {
    const mac = (process.env.CARGO_CFG_TARGET_OS ?? process.platform).match(/^(macos|darwin)$/)
    const shortcuts = settings.slice(settings.indexOf('const appShortcuts'), settings.indexOf('const normalizeExtension'))
    for (const [, label, cmd, key] of shortcuts.matchAll(/label: t\('([^']+)'\), key: (?:isMac \? '([^']+)' : )?'([^']+)'/g)) {
      if (!cmd && (key.startsWith('Cmd') ? !mac : mac && key.startsWith('Ctrl + Shift + ') && !key.endsWith('Tab'))) continue
      rows.push({ label: checkKey(label), shortcut: mac && cmd ? cmd : key })
    }
  }
  return { id, icon, title: checkKey(title), heading: checkKey(heading), subtitle: subtitle && checkKey(subtitle), rows }
}

const settings = read(source + 'SettingsView.svelte')
const navigation = settings.match(/const navItems = \$derived\(\[([\s\S]*?)\]\);/)[1]
const sections = [...navigation.matchAll(/id:\s*'([^']+)' as SettingsTabId,\s*icon: \{ component: (\w+),[^}]+\},\s*label: t\('([^']+)'\)([^}]*)/g)]
  .map(([, id, component, title, options]) => {
    const category = options.match(/category:\s*t\('([^']+)'\)/)?.[1]
    return {
      ...section(id, title, component.replace(/([a-z])([A-Z0-9])/g, '$1-$2').toLowerCase()),
      category: category && checkKey(category),
    }
  })
const expected = [...settings.match(/const SETTINGS_TAB_IDS[^=]*= \[([\s\S]*?)\];/)[1].matchAll(/'([^']+)'/g)].map(m => m[1])
if (sections.map(s => s.id).join() !== expected.join()) throw Error('Изменилась структура навигации SettingsView')

const themes = readdirSync(join(root, 'src/styles')).filter(f => f.endsWith('.css')).sort().map(theme)
const { getXtermTheme } = await importTypeScript('src/utils/theme.ts')
const terminalColors = [
  'black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white',
  'brightBlack', 'brightRed', 'brightGreen', 'brightYellow', 'brightBlue',
  'brightMagenta', 'brightCyan', 'brightWhite',
]
const hexColor = value => parseInt(value.slice(1), 16)
const terminalThemes = Object.fromEntries(themes.map(({ name }) => {
  const { background, foreground, cursor, selectionBackground, ...ansi } = getXtermTheme(name)
  const parts = selectionBackground.match(/^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/)
  const selection = parts
    ? [+parts[1], +parts[2], +parts[3], Math.round(+parts[4] * 255)].reduce((value, part) => value * 256 + part)
    : hexColor(selectionBackground) * 256 + 255
  return [name, { background: hexColor(background), foreground: hexColor(foreground),
    cursor: hexColor(cursor), selection, ansi: terminalColors.map(key => hexColor(ansi[key])) }]
}))
const fonts = readdirSync(join(root, 'public/fonts')).filter(f => f.endsWith('.ttf')).sort()
const families = [...read('src/hooks/useSystemFonts.ts').matchAll(/'([^']+)'/g)].map(m => m[1]).sort()
for (const name of readdirSync(join(root, 'src-gpui/src'), { recursive: true }).filter(f => f.endsWith('.rs'))) {
  const rust = read('src-gpui/src/' + name)
  for (const [, key] of rust.matchAll(/"((?:gpui|common|modals|onboarding|tabs|window|localTerminal|settings|connection|home|errors|terminal|forward|sftp|mcp)\.\w+)"/g)) checkKey(key)
}
// Берём геометрию из той же версии Lucide, что и компоненты Svelte.
function lucide(name) {
  const component = read('node_modules/@lucide/svelte/dist/icons/' + name + '.svelte')
  const nodes = JSON.parse(component.match(/const iconNode = (\[.*\]);/)[1])
  const shapes = nodes.map(([tag, attrs]) => {
    const attributes = Object.entries(attrs).map(([key, value]) => key + '="' + value + '"')
    return '<' + tag + ' ' + attributes.join(' ') + '/>'
  })
  return '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">' + shapes.join('') + '</svg>'
}
const icons = new Set([...sections.map(s => s.icon),
  'bookmark', 'external-link', 'cloud-upload', 'shield-alert', 'arrow-right', 'pen-line',
  'house', 'terminal', 'settings', 'plus', 'minus', 'x', 'layout-grid', 'layout-list', 'rows-2', 'search',
  'folder-plus', 'folder', 'chevron-right', 'chevron-down', 'pencil', 'trash-2', 'server', 'globe', 'ellipsis',
  'check', 'folder-open', 'file', 'refresh-cw', 'arrow-up', 'eye', 'eye-off', 'copy', 'save', 'plug', 'key-round', 'play', 'app-window', 'chevron-up', 'chevron-left', 'languages', 'sparkles', 'palette', 'pen',
  'lock-open', 'power', 'hard-drive', 'flame', 'users', 'activity', 'lock', 'clock', 'box',
  'share-2', 'loader-circle', 'shield-check',
  'upload', 'download', 'square-pen', 'mouse-pointer-2', 'shield',
  'triangle-alert', 'file-text', 'circle-check', 'circle-x', 'ban', 'cpu', 'memory-stick', 'arrow-down',
])
const vectors = Object.fromEntries([...icons].map(name => [name, lucide(name)]))
vectors['bookmark-filled'] = vectors.bookmark.replace('fill="none"', 'fill="black"')
const captions = [...read('src/components/layout/TitleBar.svelte').matchAll(/<svg\s+width="16"[\s\S]*?<\/svg>/g)]
  .map(m => m[0]).filter(svg => svg.includes('stroke-width="1"'))
if (captions.length !== 4) throw Error('Изменилась разметка кнопок окна')
for (const [i, name] of ['minimize', 'restore', 'maximize', 'close'].entries()) {
  vectors[name] = captions[i].replace('<svg', '<svg xmlns="http://www.w3.org/2000/svg"').replace('currentColor', 'black')
}
const keywords = [...settings.matchAll(/label: '([^']+)', color: '#([\da-f]{6})'/gi)]
  .map(([, label, color]) => [label, parseInt(color, 16)])
const bundle = { locales, themes, terminalThemes, families, sections, keywords }
if (process.argv[2] === '--out') {
  const dir = process.argv[3]
  const files = ['48x48.png', ...readdirSync(join(root, 'public/icons/os')).map(f => 'os/' + f)]
  const assets = files.map(f => JSON.stringify('app/' + f) + ' => include_bytes!(' +
    JSON.stringify(join(root, 'public/icons', f).replaceAll('\\', '/')) + '),')
  for (const [name, svg] of Object.entries(vectors)) {
    assets.push('"app/' + name + '.svg" => ' + JSON.stringify(svg) + '.as_bytes(),')
  }
  writeFileSync(join(dir, 'assets.rs'), 'match path {\n' + assets.join('\n') + '\n_ => return gpui_kit_assets::AllAssets.load(path),\n}')
  writeFileSync(join(dir, 'ui.json'), JSON.stringify(bundle))
  const paths = fonts.map(f => JSON.stringify(join(root, 'public/fonts', f).replaceAll('\\', '/')))
  writeFileSync(join(dir, 'fonts.rs'), 'vec![' + paths.map(p => 'std::borrow::Cow::Borrowed(&include_bytes!(' + p + ')[..])').join(',') + ']')
} else {
  console.log(Object.keys(locales).map(l => l + ' ' + Object.keys(locales[l]).length).join(', '))
  console.log(themes.length + ' тем, ' + fonts.length + ' файлов шрифтов, ' + sections.length + ' разделов')
  for (const section of sections) console.log(section.id, section.rows.map(r => r.field || r.label).join(', '))
  // Карта оставшихся привязок к WebView для следующего этапа.
  const files = readdirSync(join(root, 'src'), { recursive: true, withFileTypes: true })
  for (const entry of files.filter(e => e.name.endsWith('.svelte') || e.name.endsWith('.svelte.ts'))) {
    const file = relative(root, join(entry.parentPath, entry.name))
    const text = read(file)
    const calls = new Set([...text.matchAll(/\bipcRenderer\??\.(\w+)/g)].map(m => m[1]))
    if (calls.size) console.log(file, [...calls].join(', '))
  }
}
