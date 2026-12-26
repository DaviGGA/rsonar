export const Typed = <T extends string>({ value }: { value: T }) => <p>{value || 'vazio'}</p>;
