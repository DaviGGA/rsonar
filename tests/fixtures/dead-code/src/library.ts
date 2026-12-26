export const used = () => 1;
export const helper = () => 2; // importado em index.ts, entao tem uso
export const unusedExport = () => internal(); // ninguem importa
export const internal = () => 3; // so usado aqui dentro