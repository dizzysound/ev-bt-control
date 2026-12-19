for (const b of document.querySelectorAll('button.copy')) {
  b.onclick = async () => {
    const t = b.dataset.copy, note = document.getElementById('copied');
    try { await navigator.clipboard.writeText(t); note.textContent = 'Copied.'; }
    catch {
      const i = Object.assign(document.createElement('input'), {value: t});
      document.body.append(i); i.select();
      note.textContent = document.execCommand('copy') ? 'Copied.' : 'Select the text and copy it by hand.';
      i.remove();
    }
  };
}
