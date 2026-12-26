// Cada linha anota: ciclomatica, cognitiva, aninhamento.

export function fullName(first: string, last: string): string {
  return `${first} ${last}`; // 1, 0, 0
}

export function initials(name: string): string {
  return name.split(' ').map(part => part[0]).join(''); // 1, 0, 1 e o callback: 1, 0, 0
}

export function greeting(name?: string): string {
  return name ? `Hello, ${name}!` : 'Hello!'; // 2, 1, 0
}