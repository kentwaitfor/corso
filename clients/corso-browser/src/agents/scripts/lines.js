(read) => {
  // A page can be nested deeper than the app would read, so this gives all of it side by side.
  const { root, ...rest } = JSON.parse(read());
  const lines = [];
  const next = [[root, 0]];
  while (next.length > 0) {
    const [{ children, fingerprint, tagName, ...line }, depth] = next.pop();
    if (line.kind !== 'group') lines.push({ ...line, depth });
    if (line.kind === 'text') continue;
    const inner = line.kind === 'group' ? depth : depth + 1;
    for (const child of [...children].reverse()) next.push([child, inner]);
  }
  return JSON.stringify({ ...rest, lines });
}
