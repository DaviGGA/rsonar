// Ciclomatica: 1 + if + && + for + if + || + case*3 + if + ?: + while + catch = 13.
// Cognitiva: if 1, && 1, for 1, if 2, || 1, continue rotulado 1, switch 2, if 3, ?: 4, else 1,
// while 1, catch 1 = 19.
// Aninhamento: for > switch > if = 3.
export function route(requests, table) {
  if (!requests && !table) {
    return [];
  }
  const results = [];
  outer: for (const request of requests) {
    if (!request.path || request.cancelled) {
      continue outer;
    }
    switch (request.method) {
      case 'GET':
        results.push(table.read(request.path));
        break;
      case 'POST':
      case 'PUT':
        if (request.body) {
          results.push(table.write(request.path, request.raw ? request.body : request.body.trim()));
        } else {
          results.push(null);
        }
        break;
      default:
        results.push(undefined);
    }
  }
  while (results.at(-1) === undefined) {
    results.pop();
  }
  try {
    table.flush();
  } catch (error) {
    table.report(error);
  }
  return results;
}

// Abaixo de todos os limites, para comparacao: 1, 0, 0.
export const noop = () => {};