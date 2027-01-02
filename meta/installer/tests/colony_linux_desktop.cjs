// Private HTML handler shared by the opt-in installed Forge journeys.
'use strict';
const fs = require('node:fs');
const { execFileSync } = require('node:child_process');
const { join } = require('node:path');
const { pathToFileURL } = require('node:url');
const { setTimeout: delay } = require('node:timers/promises');

async function linuxDesktop(root) {
  if (process.platform !== 'linux') throw Error('Requires Linux');
  fs.accessSync('/usr/bin/gio', fs.constants.X_OK);
  // xdg-open in a headless generic session may try a text browser instead
  // of the private MIME handler. Select its GIO backend only in this home.
  const env = {
    HOME: root, USER: process.env.USER, LANG: 'C.UTF-8', PATH: process.env.PATH,
    PYTHON_BIN: process.env.PYTHON_BIN, XDG_CURRENT_DESKTOP: 'GNOME',
    XDG_DATA_HOME: join(root, 'data'), XDG_CONFIG_HOME: join(root, 'config'),
  };
  fs.mkdirSync(join(env.XDG_DATA_HOME, 'applications'), { recursive: true });
  fs.mkdirSync(env.XDG_CONFIG_HOME);
  fs.writeFileSync(join(env.XDG_CONFIG_HOME, 'mimeapps.list'),
    '[Default Applications]\ntext/html=Colony.desktop;\n');
  fs.writeFileSync(join(env.XDG_DATA_HOME, 'applications/Colony.desktop'),
    '[Desktop Entry]\nType=Application\nName=Colony\nMimeType=text/html;\nExec=' + root + '/receive %u\n');
  fs.writeFileSync(join(root, 'receive'),
    '#!/bin/sh\nset -eu\nprintf %s "$1" > "$HOME/next"\nmv "$HOME/next" "$HOME/open"\n', { mode: 0o700 });

  // Exercise the same opener as Forge before a real launch page exists.
  const probe = join(root, 'probe.html');
  const opened = join(root, 'open');
  const uri = pathToFileURL(probe).href;
  fs.writeFileSync(probe, '<!doctype html><title>Forge desktop check</title>', { mode: 0o600 });
  const [opener, ...args] = fs.existsSync('/usr/bin/xdg-open')
    ? ['/usr/bin/xdg-open'] : ['/usr/bin/gio', 'open'];
  execFileSync(opener, [...args, uri], {
    env: { ...env, PATH: '/bin:/usr/bin' }, cwd: root, stdio: 'ignore', timeout: 5000,
  });
  for (let i = 0; i < 50 && !fs.existsSync(opened); i++) await delay(100);
  if (!fs.existsSync(opened) || ![probe, uri].includes(fs.readFileSync(opened, 'utf8'))) {
    throw Error('The Linux desktop did not deliver HTML to the private Forge test handler.');
  }
  fs.unlinkSync(opened);
  fs.unlinkSync(probe);
  return env;
}

module.exports = { linuxDesktop };
