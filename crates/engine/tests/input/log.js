const name = (n) => !n ? '-' : n === window ? 'window' : n === document ? 'document' : (n.id || n.nodeName.toLowerCase());
const log = (...a) => console.log(a.join(' '));
const keys = (e) => ['ctrl', 'shift', 'alt', 'meta'].filter((k) => e[k + 'Key']).join('+');
const tell = (e, f) => log(e.type, name(e.target), f?.(e) ?? '');
const watch = (kinds, f) => {
  for (const k of kinds.split(' ')) {
    if (!/enter$|leave$/.test(k) || k.startsWith('drag')) addEventListener(k, (e) => tell(e, f), { capture: true, passive: false });
    // These do not bubble.
    else for (const n of document.querySelectorAll('*')) n.addEventListener(k, (e) => { if (e.target === n) tell(e, f); });
  }
};
const mouse = (e) => [e.button, e.buttons, e.detail, e.relatedTarget !== undefined && e.relatedTarget ? 'from ' + name(e.relatedTarget) : '', keys(e)].join(' ');
const pointer = (e) => [mouse(e), e.pointerType, e.isPrimary, e.pressure].join(' ');
const MOUSE = 'mousemove mousedown mouseup mouseover mouseout mouseenter mouseleave click dblclick auxclick contextmenu';
const POINTER = 'pointermove pointerdown pointerup pointercancel pointerover pointerout pointerenter pointerleave gotpointercapture lostpointercapture';
const FOCUS = 'focus blur focusin focusout';
const FORM = 'input change submit reset invalid select';
const KEYS = 'keydown keypress keyup';
const watchForms = () => {
  watch('beforeinput input', (e) => [e.inputType, JSON.stringify(e.data)].join(' '));
  watch('change submit reset invalid select', (e) => e.submitter ? name(e.submitter) : '');
};
const all = () => {
  watch(MOUSE, mouse); watch(POINTER, pointer);
  watch(FOCUS, (e) => 'from ' + name(e.relatedTarget));
  watchForms();
  watch(KEYS, (e) => [e.key, e.code, e.keyCode, e.charCode, e.which, e.location, e.repeat, keys(e)].join(' '));
  watch('wheel', (e) => [e.deltaX, e.deltaY, e.deltaMode, e.cancelable].join(' '));
  watch('copy cut paste', (e) => JSON.stringify(e.clipboardData.getData('text/plain')));
};
