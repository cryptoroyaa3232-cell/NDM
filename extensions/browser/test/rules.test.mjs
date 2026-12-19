import assert from 'node:assert/strict';
import { test } from 'node:test';
import { DEFAULT_CONFIG, baseName, classifyMedia, cookieHeader, decideCapture, extensionOf, hostExcluded, pickLinks } from '../src/rules.js';

const cfg = { ...DEFAULT_CONFIG, extensions: ['zip', 'iso', 'mp4', 'exe'], excluded_hosts: ['bank.example'] };

test('listed file types are captured, others stay with the browser', () => {
  assert.equal(decideCapture({ url: 'https://cdn.example/a.zip' }, cfg).capture, true);
  assert.equal(decideCapture({ url: 'https://cdn.example/a.ISO?x=1' }, cfg).capture, true);
  assert.equal(decideCapture({ url: 'https://example.com/page.html', mime: 'text/html' }, cfg).capture, false);
  assert.equal(decideCapture({ url: 'https://example.com/download?id=3', mime: 'application/octet-stream' }, cfg).reason, 'mime');
  assert.equal(decideCapture({ url: 'https://example.com/x', filename: 'C:\\Users\\me\\Downloads\\setup.exe' }, cfg).capture, true);
});

test('non-http schemes are never captured', () => {
  for (const url of ['blob:https://a.example/uuid', 'data:text/plain,hi', 'file:///C:/a.zip', 'ftp://h/a.zip', 'javascript:1']) {
    assert.deepEqual(decideCapture({ url }, cfg), { capture: false, reason: 'scheme' }, url);
  }
});

test('excluded sites, small files and the off switch are respected', () => {
  assert.equal(decideCapture({ url: 'https://www.bank.example/a.zip' }, cfg).reason, 'excluded');
  assert.equal(decideCapture({ url: 'https://ok.example/a.zip', referrer: 'https://bank.example/home' }, cfg).reason, 'excluded');
  assert.equal(decideCapture({ url: 'https://notbank.example/a.zip' }, cfg).capture, true, 'suffix must be a whole label');
  const big = { ...cfg, min_size_kb: 100 };
  assert.equal(decideCapture({ url: 'https://x.example/a.zip', fileSize: 1000 }, big).reason, 'small');
  assert.equal(decideCapture({ url: 'https://x.example/a.zip', fileSize: -1 }, big).capture, true, 'unknown size is allowed');
  assert.equal(decideCapture({ url: 'https://x.example/a.zip' }, cfg, false).reason, 'off');
  assert.equal(decideCapture({ url: 'https://x.example/a.zip' }, { ...cfg, capture: false }).reason, 'off');
});

test('helpers', () => {
  assert.equal(extensionOf('a/b/c.tar.GZ'), 'gz');
  assert.equal(extensionOf('noext'), '');
  assert.equal(extensionOf('.hidden'), '');
  assert.equal(baseName('C:\\a\\b.zip'), 'b.zip');
  assert.equal(baseName('/x/y.zip'), 'y.zip');
  assert.equal(hostExcluded('a.b.example.com', ['example.com']), true);
  assert.equal(hostExcluded('badexample.com', ['example.com']), false);
});

test('cookie header drops anything that could break a header', () => {
  assert.equal(cookieHeader([{ name: 'a', value: '1' }, { name: 'b', value: '2' }]), 'a=1; b=2');
  assert.equal(cookieHeader([{ name: 'a', value: '1\r\nX: y' }, { name: 'ok', value: 'v' }]), 'ok=v');
  assert.equal(cookieHeader([{ name: 'a;b', value: '1' }]), '');
  assert.equal(cookieHeader(undefined), '');
});

test('streams are recognised, their pieces and tiny responses are not', () => {
  assert.equal(classifyMedia('https://x.example/live/index.m3u8?t=1', ''), 'hls');
  assert.equal(classifyMedia('https://x.example/stream', 'application/vnd.apple.mpegurl'), 'hls');
  assert.equal(classifyMedia('https://x.example/manifest.mpd', ''), 'dash');
  assert.equal(classifyMedia('https://x.example/v.mp4', 'video/mp4', '5000000'), 'file');
  assert.equal(classifyMedia('https://x.example/v.mp4', 'video/mp4', '1000'), null);
  assert.equal(classifyMedia('https://x.example/seg1.ts', 'video/mp2t', '900000'), null);
  assert.equal(classifyMedia('https://x.example/a.js', 'text/javascript'), null);
  assert.equal(classifyMedia('javascript:1', 'video/mp4'), null);
});

test('page links are filtered by type, site, duplicates and a cap', () => {
  const links = ['https://a.example/1.zip', 'https://a.example/1.zip', 'https://a.example/p.html', 'https://bank.example/2.zip', 'mailto:x@y.z', 'https://a.example/3.ISO'];
  assert.deepEqual(pickLinks(links, cfg), ['https://a.example/1.zip', 'https://a.example/3.ISO']);
  const many = Array.from({ length: 200 }, (_, i) => `https://a.example/${i}.zip`);
  assert.equal(pickLinks(many, cfg).length, 50);
  assert.equal(pickLinks(many, cfg, 5).length, 5);
});
