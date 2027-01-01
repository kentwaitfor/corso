(resolveElement) => {
    const element = resolveElement();
    if (!element || !element.isConnected) return { staleRef: true };
    if (typeof element.focus === 'function') {
      element.focus({ preventScroll: true });
    }
    const root = typeof element.getRootNode === 'function' ? element.getRootNode() : element.ownerDocument;
    const active = root && 'activeElement' in root ? root.activeElement : element.ownerDocument?.activeElement;
    const focused = Boolean(
      active &&
        (active === element ||
          (typeof element.contains === 'function' && element.contains(active))),
    );
    if (!focused) {
      return { focused: false };
    }
    const tagName = element.tagName ? element.tagName.toLowerCase() : '';
    const inputType = tagName === 'input'
      ? String(element.getAttribute('type') || 'text').toLowerCase()
      : '';
    const isTextInput =
      tagName === 'textarea' ||
      (tagName === 'input' &&
        !['button', 'checkbox', 'color', 'file', 'hidden', 'image', 'radio', 'range', 'reset', 'submit'].includes(inputType));
    if (isTextInput && typeof element.setSelectionRange === 'function') {
      try {
        const end = typeof element.value === 'string' ? element.value.length : 0;
        element.setSelectionRange(end, end);
      } catch {
        // Input types such as email and number reject setSelectionRange.
      }
    } else if (element.isContentEditable === true) {
      const selection = element.ownerDocument?.defaultView?.getSelection?.();
      if (selection) {
        const range = element.ownerDocument.createRange();
        range.selectNodeContents(element);
        range.collapse(false);
        selection.removeAllRanges();
        selection.addRange(range);
      }
    }
    return { focused: true };
  }
