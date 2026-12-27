import { createHash, createPrivateKey, createPublicKey, sign, verify } from 'node:crypto';
import { createReadStream, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const [, , version, assets] = process.argv;
if (!/^(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}$/.test(version)) {
  throw new Error('Expected a stable x.y.z release');
}

const key = createPrivateKey({
  key: Buffer.from(process.env.UPDATE_SIGNING_KEY ?? '', 'base64'),
  type: 'pkcs8',
  format: 'der',
});
delete process.env.UPDATE_SIGNING_KEY;
const publicKey = createPublicKey(key);
const expected = readFileSync(new URL('../update-public-key.txt', import.meta.url), 'ascii').trim();
if (key.asymmetricKeyType !== 'ed25519' ||
    publicKey.export({format: 'jwk'}).x !== Buffer.from(expected, 'base64').toString('base64url')) {
  throw new Error('UPDATE_SIGNING_KEY does not match the embedded public key');
}

const installer = `ZhenxinHex-${version}-windows-x64-setup.exe`;
const file = join(assets, installer);
const size = statSync(file).size;
if (!size || size > 256 * 1024 * 1024) throw new Error('Invalid installer size');
const hash = createHash('sha256');
for await (const chunk of createReadStream(file)) hash.update(chunk);
const payload = Buffer.from(JSON.stringify({
  repository: 'JxQg/ZhenxinHex', version, installer, size, sha256: hash.digest('hex'),
}));
const signature = sign(null, payload, key);
if (!verify(null, payload, publicKey, signature)) throw new Error('Manifest self-check failed');
writeFileSync(join(assets, 'ZhenxinHex-update.json'), JSON.stringify({
  payload: payload.toString('base64'), signature: signature.toString('base64'),
}));
