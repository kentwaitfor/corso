async (readFunction, readElement) => {
    const __PASEO_BROWSER_EVALUATE__ = true;
    try {
      const userFunction = readFunction();
      if (typeof userFunction !== 'function') {
        throw new Error('browser_evaluate input must evaluate to a function.');
      }
      const args = [];
      if (readElement) {
        const element = readElement();
        if (!element) return { staleRef: true };
        args.push(element);
      }
      const value = await userFunction(...args);
      const resultJson = JSON.stringify(value) ?? 'null';
      if (resultJson.length <= 80000) {
        return { ok: true, resultJson, truncated: false };
      }
      return {
        ok: true,
        resultJson: JSON.stringify(resultJson.slice(0, 79000)),
        truncated: true
      };
    } catch (error) {
      return { error: error instanceof Error ? error.message : String(error) };
    }
  }
