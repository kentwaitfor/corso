(resolve, nextValue) => {
    const resolved = resolve();
    if (!resolved.ok) return resolved;
    const element = resolved.element;
    element.scrollIntoView({ block: 'center', inline: 'center' });
    element.focus();
    if ('value' in element) {
      const view = element.ownerDocument.defaultView;
      let prototype = null;
      if (element.tagName === 'INPUT') {
        prototype = view.HTMLInputElement.prototype;
      } else if (element.tagName === 'TEXTAREA') {
        prototype = view.HTMLTextAreaElement.prototype;
      }
      // Bypass instance setters so framework value trackers observe the input event as a change.
      if (prototype) Object.getOwnPropertyDescriptor(prototype, 'value').set.call(element, nextValue);
      else element.value = nextValue;
      element.dispatchEvent(new Event('input', { bubbles: true }));
      element.dispatchEvent(new Event('change', { bubbles: true }));
      return { ok: true };
    }
    element.textContent = nextValue;
    element.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: nextValue }));
    return { ok: true };
  }
