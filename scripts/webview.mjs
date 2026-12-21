// Optional Node 22+ adapter for the app's own debug-enabled WebView.
import {execFileSync} from 'node:child_process';
import {pathToFileURL} from 'node:url';
import assert from 'node:assert/strict';

function compact(nodes) {
  return nodes.filter(n => !n.ignored && n.name?.value && n.role?.value !== 'InlineTextBox')
    .slice(0, 80).map(n => [n.role.value, String(n.name.value).slice(0, 160)]);
}

async function inspect(port) {
  const host = '127.0.0.1:' + port;
  const response = await fetch('http://' + host + '/json/list', {redirect:'error', signal:AbortSignal.timeout(3000)});
  const pages = (await response.json()).filter(p => p.type === 'page');
  if (pages.length !== 1) throw Error('Expected one WebView page');
  const path = new URL(pages[0].webSocketDebuggerUrl).pathname;
  if (!path.startsWith('/devtools/page/')) throw Error('Unexpected WebView target');
  const socket = new WebSocket('ws://' + host + path);
  try {
    const nodes = await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(Error('CDP timeout')), 5000);
      timer.unref();
      socket.onopen = () => socket.send(JSON.stringify({id:1,method:'Accessibility.getFullAXTree'}));
      socket.onerror = () => reject(Error('CDP unavailable'));
      socket.onmessage = event => {
        const message = JSON.parse(event.data);
        if (message.id !== 1) return;
        if (message.error) reject(Error('WebView accessibility unavailable'));
        else resolve(message.result.nodes);
      };
    });
    console.log(JSON.stringify({ui:compact(nodes),total:nodes.length}));
  } finally { socket.close(); }
}

const [adbPath,serial,pkg] = process.argv.slice(2);
if (adbPath === '--test') {
  assert.deepEqual(compact([{ignored:true},{name:{value:'OK'},role:{value:'button'}}]),[['button','OK']]);
} else if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (!serial || !/^[a-zA-Z][\w.]*$/.test(pkg ?? '')) throw Error('Invalid package or serial');
  const adb = (...args) => execFileSync(adbPath, ['-s', serial, ...args], {encoding:'utf8',timeout:5000,windowsHide:true}).trim();
  const pid = adb('shell','pidof',pkg);
  if (!/^\d+$/.test(pid)) throw Error('Expected one running app process');
  const port = adb('forward','tcp:0','localabstract:webview_devtools_remote_' + pid);
  if (!/^\d+$/.test(port)) throw Error('Invalid ADB port');
  try { await inspect(port); }
  finally { adb('forward','--remove','tcp:' + port); }
}
