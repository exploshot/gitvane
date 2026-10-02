const fs = require('node:fs/promises');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const sharp = require('sharp');
const { GlobalFonts, convertSVGTextToPath, createCanvas } = require('@napi-rs/canvas');

const ROOT = __dirname;
const ASSETS = path.join(ROOT, 'assets');
const EXPORTS = path.join(ROOT, 'exports');
const FONT = path.resolve(ROOT, '../../src/assets/fonts/ibm-plex-sans-latin-700-normal.woff2');
const PALETTE = { teal: '#20BDBB', violet: '#8052FF', ink: '#19212D', paper: '#FFFFFF', tile: '#111821' };
const SIZE = 256;
const PNG_SIZES = [16, 24, 32, 48, 64, 128, 256, 512, 1024];
const NODE = 'M 78 64 A 29 29 0 1 1 20 64 A 29 29 0 1 1 78 64 Z M 61 64 A 12 12 0 1 0 37 64 A 12 12 0 1 0 61 64 Z';
const BODY = 'M 61 77 L 122 176 Q 129 187 136 176 L 188 94 L 175 86 Q 173 85 175 84 L 229 52 Q 232 50 232 54 L 233 116 Q 233 119 230 117 L 217 109 L 164 193 Q 150 215 130 215 Q 109 215 96 193 L 25 78 Z';
const RIGHT = 'M 136 176 L 188 94 L 175 86 Q 173 85 175 84 L 229 52 Q 232 50 232 54 L 233 116 Q 233 119 230 117 L 217 109 L 164 193 Q 150 215 130 215 Q 118 215 125 201 Z';

function mark(color) {
  const left = color || PALETTE.teal;
  return `<path fill="${left}" d="${BODY}"/><path fill="${left}" fill-rule="evenodd" d="${NODE}"/>${color ? '' : `<path fill="${PALETTE.violet}" d="${RIGHT}"/>`}`;
}

function svg(body, width = SIZE, height = SIZE, title = 'GitVane') {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" role="img" aria-label="${title}">\n  <title>${title}</title>\n  ${body}\n</svg>\n`;
}

function lockup(color, textColor) {
  const canvas = createCanvas(600, 176);
  const ctx = canvas.getContext('2d');
  ctx.font = '700 88px "GitVane Plex"';
  const width = Math.ceil(190 + ctx.measureText('GitVane').width + 12);
  const editable = svg(`<g transform="scale(0.6875)">${mark(color)}</g><text x="190" y="117" font-family="GitVane Plex" font-size="88" font-weight="700" fill="${textColor}">GitVane</text>`, width, 176);
  const outlined = convertSVGTextToPath(editable).toString();
  if (outlined.includes('<text') || !outlined.includes('<path')) throw new Error('Wordmark was not outlined');
  return outlined.replace(/<svg\b/, `<svg viewBox="0 0 ${width} 176" role="img" aria-label="GitVane"`);
}

function nested(source, x, y, width, height) {
  return source.replace(/<\?xml[^>]+>\s*/, '').replace(/<svg\b[^>]*>/, `<svg x="${x}" y="${y}" width="${width}" height="${height}" viewBox="${source.match(/viewBox="([^"]+)"/)[1]}">`);
}

async function render(source, size, output) {
  const sized = source.replace(`width="${SIZE}" height="${SIZE}"`, `width="${size}" height="${size}"`);
  await sharp(Buffer.from(sized)).png().toFile(output);
}

async function main() {
  await fs.mkdir(ASSETS, { recursive: true });
  await fs.mkdir(EXPORTS, { recursive: true });
  if (!GlobalFonts.registerFromPath(FONT, 'GitVane Plex')) throw new Error('Bundled IBM Plex Sans Bold unavailable');
  const vectors = {
    'gitvane-mark.svg': svg(mark()),
    'gitvane-mark-dark.svg': svg(mark(PALETTE.ink)),
    'gitvane-mark-light.svg': svg(mark(PALETTE.paper)),
    'gitvane-lockup-on-light.svg': lockup(null, PALETTE.ink),
    'gitvane-lockup-on-dark.svg': lockup(null, PALETTE.paper),
    'gitvane-lockup-mono-dark.svg': lockup(PALETTE.ink, PALETTE.ink),
    'gitvane-lockup-mono-light.svg': lockup(PALETTE.paper, PALETTE.paper),
    'gitvane-app-icon.svg': svg(`<rect x="16" y="16" width="224" height="224" rx="50" fill="${PALETTE.tile}"/><g transform="translate(25.6 29.6) scale(0.8)">${mark()}</g>`),
  };
  for (const [name, source] of Object.entries(vectors)) await fs.writeFile(path.join(ASSETS, name), source);
  const validation = { svgCount: Object.keys(vectors).length, palette: PALETTE, sourceFont: path.relative(ROOT, FONT), markExports: [] };
  for (const size of PNG_SIZES) {
    const output = path.join(EXPORTS, `gitvane-mark-${size}.png`);
    await render(vectors['gitvane-mark.svg'], size, output);
    const { data, info } = await sharp(output).ensureAlpha().raw().toBuffer({ resolveWithObject: true });
    let transparent = 0;
    let opaque = 0;
    let partial = 0;
    for (let i = 3; i < data.length; i += 4) {
      if (data[i] === 0) transparent += 1;
      else if (data[i] === 255) opaque += 1;
      else partial += 1;
    }
    if (info.width !== size || info.height !== size || transparent === 0 || opaque === 0) throw new Error(`Invalid ${size}px mark export`);
    validation.markExports.push({ size, channels: info.channels, transparentPixels: transparent, opaquePixels: opaque, antialiasedPixels: partial });
  }
  await render(vectors['gitvane-app-icon.svg'], 1024, path.join(EXPORTS, 'gitvane-app-icon-1024.png'));
  const iconSizes = [16, 32, 48, 64, 128, 256];
  const iconImages = [];
  for (const size of iconSizes) iconImages.push(await sharp(Buffer.from(vectors['gitvane-app-icon.svg']), { density: 288 }).resize(size, size).png().toBuffer());
  const header = Buffer.alloc(6 + iconSizes.length * 16);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(iconSizes.length, 4);
  let offset = header.length;
  iconImages.forEach((buffer, index) => {
    const entry = 6 + index * 16;
    header[entry] = iconSizes[index] % 256;
    header[entry + 1] = iconSizes[index] % 256;
    header.writeUInt16LE(1, entry + 4);
    header.writeUInt16LE(32, entry + 6);
    header.writeUInt32LE(buffer.length, entry + 8);
    header.writeUInt32LE(offset, entry + 12);
    offset += buffer.length;
  });
  await fs.writeFile(path.join(EXPORTS, 'gitvane-app-icon.ico'), Buffer.concat([header, ...iconImages]));
  const iconset = path.join(ROOT, '.render-tmp', 'GitVane.iconset');
  await fs.mkdir(iconset, { recursive: true });
  for (const size of [16, 32, 128, 256, 512]) {
    await render(vectors['gitvane-app-icon.svg'], size, path.join(iconset, `icon_${size}x${size}.png`));
    await render(vectors['gitvane-app-icon.svg'], size * 2, path.join(iconset, `icon_${size}x${size}@2x.png`));
  }
  execFileSync('/usr/bin/iconutil', ['-c', 'icns', '-o', path.join(EXPORTS, 'gitvane-app-icon.icns'), iconset]);
  await fs.rm(path.join(ROOT, '.render-tmp'), { recursive: true });
  let board = `<rect width="1200" height="940" fill="#F5F7FA"/><rect x="600" width="600" height="940" fill="${PALETTE.tile}"/>`;
  board += `<g font-family="sans-serif"><text x="52" y="56" font-size="15" font-weight="700" letter-spacing="2" fill="#5C6674">GITVANE / CONCEPT B</text><text x="652" y="56" font-size="15" font-weight="700" letter-spacing="2" fill="#A5AFBE">PRODUCTION VECTOR / DARK</text></g>`;
  board += nested(vectors['gitvane-mark.svg'], 146, 84, 308, 308) + nested(vectors['gitvane-mark.svg'], 746, 84, 308, 308);
  board += nested(vectors['gitvane-lockup-on-light.svg'], 52, 425, 496, 155) + nested(vectors['gitvane-lockup-on-dark.svg'], 652, 425, 496, 155);
  board += nested(vectors['gitvane-mark-dark.svg'], 72, 629, 104, 104) + nested(vectors['gitvane-mark-light.svg'], 672, 629, 104, 104);
  board += nested(vectors['gitvane-app-icon.svg'], 425, 605, 128, 128) + nested(vectors['gitvane-app-icon.svg'], 1025, 605, 128, 128);
  for (const [column, text] of [[0, '#5C6674'], [600, '#A5AFBE']]) {
    board += `<g font-family="sans-serif" font-size="12" fill="${text}"><text x="${column + 52}" y="800">ACTUAL PIXELS</text><text x="${column + 196}" y="862">24</text><text x="${column + 284}" y="862">32</text><text x="${column + 391}" y="862">48</text><text x="${column + 52}" y="905">TEAL #20BDBB     VIOLET #8052FF     IBM PLEX SANS BOLD</text></g>`;
    for (const [size, x] of [[24, 192], [32, 276], [48, 376]]) {
      const png = await fs.readFile(path.join(EXPORTS, `gitvane-mark-${size}.png`));
      board += `<image x="${column + x}" y="${836 - size}" width="${size}" height="${size}" href="data:image/png;base64,${png.toString('base64')}"/>`;
    }
  }
  await fs.writeFile(path.join(ROOT, 'contact-sheet.svg'), svg(board, 1200, 940, 'GitVane concept B asset review'));
  await sharp(Buffer.from(svg(board, 1200, 940))).png().toFile(path.join(ROOT, 'contact-sheet.png'));
  const app = await sharp(path.join(EXPORTS, 'gitvane-app-icon-1024.png')).raw().toBuffer({ resolveWithObject: true });
  validation.appIcon = { size: app.info.width, channels: app.info.channels, topLeftAlpha: app.data[3], centerAlpha: app.data[((512 * 1024 + 512) * 4) + 3] };
  validation.icoSizes = iconSizes;
  validation.icnsCreated = true;
  await fs.writeFile(path.join(ROOT, 'validation.json'), JSON.stringify(validation, null, 2) + '\n');
  console.log(JSON.stringify(validation, null, 2));
}

main().catch(error => { console.error(error); process.exitCode = 1; });
