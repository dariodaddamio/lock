// Serves a built site the way a host for plain files does. node serve.mjs <folder> [port]
import { createReadStream, existsSync, statSync } from 'node:fs';
import { createServer } from 'node:http';
import { extname, join, normalize, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createGzip } from 'node:zlib';

const types = {
  '.css': 'text/css',
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript',
  '.json': 'application/json',
  '.mp4': 'video/mp4',
  '.svg': 'image/svg+xml',
  '.wasm': 'application/wasm',
  '.webp': 'image/webp',
  '.woff2': 'font/woff2',
  '.xml': 'application/xml',
};
const packed = new Set(['.css', '.html', '.js', '.json', '.svg', '.xml']);

export function serve(folder, port = 0) {
  const root = resolve(folder);
  const server = createServer((request, response) => {
    const path = decodeURIComponent(new URL(request.url, 'http://localhost').pathname);
    let file = join(root, normalize(path));
    if (!file.startsWith(root)) return response.writeHead(403).end();
    if (existsSync(file) && statSync(file).isDirectory()) {
      if (!path.endsWith('/')) return response.writeHead(301, { location: `${path}/` }).end();
      file = join(file, 'index.html');
    }
    const found = existsSync(file);
    if (!found) file = join(root, '404.html');
    const kind = extname(file);
    const zip = packed.has(kind) && request.headers['accept-encoding']?.includes('gzip');
    response.writeHead(found ? 200 : 404, {
      'content-type': types[kind] ?? 'application/octet-stream',
      ...(zip && { 'content-encoding': 'gzip' }),
    });
    const body = createReadStream(file);
    if (zip) body.pipe(createGzip()).pipe(response);
    else body.pipe(response);
  });
  return new Promise((done) =>
    server.listen(port, '127.0.0.1', () => done({ address: `http://127.0.0.1:${server.address().port}`, close: () => server.close() })),
  );
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { address } = await serve(process.argv[2] ?? 'dist', Number(process.argv[3] ?? 4321));
  console.log(address);
}
