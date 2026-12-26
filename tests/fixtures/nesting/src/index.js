// Seis estruturas abertas no ponto mais fundo, na linha 10.
export function pyramid(groups) {
  for (const group of groups) {
    if (group.active) {
      try {
        while (group.next()) {
          switch (group.kind) {
            case 'a':
              group.items.forEach(item => { // funcao aninhada: sexto nivel
                console.log(item); // eslint-disable-line
              });
          }
        }
      } catch (error) {
        console.error(error);
      }
    }
  }
}

// A mesma logica com saidas antecipadas: profundidade 2.
export function flat(groups) {
  for (const group of groups) {
    if (!group.active) continue;
    drain(group);
  }
}

function drain(group) {
  while (group.next()) {
    if (group.kind === 'a') console.log(group.items);
  }
}