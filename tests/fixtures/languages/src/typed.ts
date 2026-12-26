export const typed = <T,>(value: T | null): value is T => value !== null && value !== undefined;
export enum Color { Red, Blue }
