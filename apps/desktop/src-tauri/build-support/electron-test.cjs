// A local, signed-out chat composer. The window title reports the exact
// text the editor received, independent of CommaBird's success indication.
const { app, BrowserWindow } = require('electron')

const html = `<!doctype html>
<main>
  <div id="stream"></div>
  <input id="search" aria-label="Search">
  <div id="composer" role="textbox" aria-multiline="true" contenteditable="true"><p><br></p></div>
</main>
<script>
  const composer = document.getElementById('composer')
  const report = () => {
    document.title = 'CommaBird composer | ' + (composer.textContent || '(empty)')
  }
  composer.addEventListener('focus', report)
  composer.addEventListener('input', report)
  const search = document.getElementById('search')
  function ready() {
    if (document.readyState !== 'complete' || !document.hasFocus()) return requestAnimationFrame(ready)
    search.focus()
    requestAnimationFrame(() => {
      if (!document.hasFocus() || document.activeElement !== search) return ready()
      document.title = 'CommaBird search'
    })
  }
  requestAnimationFrame(ready)
  let n = 0
  setInterval(() => { document.getElementById('stream').textContent = 'Message ' + ++n }, 120)
</script>`

let win
app.whenReady().then(() => {
  win = new BrowserWindow({ webPreferences: { sandbox: true, contextIsolation: true, nodeIntegration: false } })
  win.loadURL('data:text/html;charset=utf-8,' + encodeURIComponent(html))
})
app.on('window-all-closed', () => app.quit())
