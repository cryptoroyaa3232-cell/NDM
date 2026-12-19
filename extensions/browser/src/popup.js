import { api, isEnabled, loadConfig, sendToNova } from './core.js';
import { shortUrl } from './rules.js';

const $ = (id) => document.getElementById(id);
const t = (key) => api.i18n.getMessage(key) || key;
const lang = api.i18n.getUILanguage ? api.i18n.getUILanguage() : 'en';
document.documentElement.lang = lang;
document.documentElement.dir = /^(fa|ar|he|ur)/.test(lang) ? 'rtl' : 'ltr';

function flash(button, text) {
  const old = button.textContent;
  button.textContent = text;
  setTimeout(() => (button.textContent = old), 1400);
}

async function render() {
  $('enabled-label').textContent = t('popupCapture');
  $('page').textContent = t('sendPage');
  $('media-title').textContent = t('mediaTitle');
  $('hint').textContent = t('rulesHint');

  const enabled = await isEnabled();
  $('enabled').checked = enabled;
  $('enabled').onchange = async (e) => {
    await api.storage.local.set({ enabled: e.target.checked });
  };

  const { hostOk, appRunning } = await loadConfig(true);
  const status = $('status');
  status.className = 'status' + (hostOk ? '' : ' bad');
  status.textContent = hostOk ? (appRunning ? t('statusOk') : t('statusAppClosed')) : t('statusNoHost');

  // Firefox asks for site access at the user's pace; without it cookies and stream detection do nothing.
  const granted = api.permissions ? await api.permissions.contains({ origins: ['<all_urls>'] }) : true;
  const grant = $('grant');
  grant.hidden = granted;
  grant.textContent = t('grantAccess');
  grant.onclick = async () => {
    if (await api.permissions.request({ origins: ['<all_urls>'] })) render();
  };

  const [tab] = await api.tabs.query({ active: true, currentWindow: true });
  $('page').onclick = async (e) => {
    const ok = tab && tab.url ? await sendToNova('media', { url: tab.url }) : false;
    flash(e.target, ok ? t('sent') : t('failed'));
  };

  const list = $('media');
  list.replaceChildren();
  const key = tab ? `media:${tab.id}` : null;
  const store = api.storage.session || api.storage.local;
  const items = key ? (await store.get(key))[key] || [] : [];
  if (!items.length) {
    const li = document.createElement('li');
    li.className = 'empty';
    li.textContent = t('mediaNone');
    list.append(li);
    return;
  }
  for (const m of items.slice().reverse()) {
    const li = document.createElement('li');
    const kind = document.createElement('span');
    kind.className = 'kind';
    kind.textContent = m.kind;
    const url = document.createElement('span');
    url.className = 'url';
    url.title = m.url;
    url.textContent = shortUrl(m.url);
    const btn = document.createElement('button');
    btn.textContent = t('download');
    btn.onclick = async () => {
      // Streams go to the media engine; plain files keep the page as referrer and the session cookies.
      const ok = await sendToNova(m.kind === 'file' ? 'download' : 'media', { url: m.url, referrer: tab && tab.url });
      flash(btn, ok ? t('sent') : t('failed'));
    };
    li.append(kind, url, btn);
    list.append(li);
  }
}

render();
