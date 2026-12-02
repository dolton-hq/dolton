// The page of an application that was exported from Dolton, in a folder with no Dolton.
// The page asks for its records and for its reader at addresses beside it (api/…). No
// service answers there, so this file answers: the records that were exported, and a
// reader who is a guest. A change of a record holds until the page is loaded again. The
// folder has no team and no agent: every other address under api/ gets a refusal.
(() => {
  const data = __DATA__;
  const real = window.fetch.bind(window);
  const folder = new URL('.', location.href).href + 'api/';
  const answer = (status, body) =>
    Promise.resolve(
      new Response(JSON.stringify(body), {
        status,
        headers: { 'content-type': 'application/json' },
      })
    );
  window.fetch = (input, init) => {
    const address = new URL(typeof input === 'string' ? input : input.url, location.href).href;
    if (!address.startsWith(folder)) return real(input, init);
    const [kind, name, key] = address
      .slice(folder.length)
      .split(/[?#]/)[0]
      .split('/')
      .map(decodeURIComponent);
    const method = ((init && init.method) || input.method || 'GET').toUpperCase();
    if (kind === 'records' && name) {
      const records = data.records[name] || (data.records[name] = {});
      if (method === 'GET' && !key) return answer(200, { records });
      if (method === 'PUT' && key) {
        try {
          records[key] = JSON.parse(init.body);
        } catch (_) {
          return answer(400, { error: 'the record is no JSON' });
        }
        return answer(200, { ok: true });
      }
      if (method === 'DELETE' && key) {
        delete records[key];
        return answer(200, { ok: true });
      }
    }
    if (kind === 'team' && name === 'me' && method === 'GET') {
      return answer(200, { id: 'guest', name: 'Guest', guest: true, team: data.title });
    }
    return answer(400, {
      error: 'this is an exported application: it has no team and no agent',
    });
  };
})();
