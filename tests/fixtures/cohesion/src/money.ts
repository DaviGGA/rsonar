export class Money {
  constructor(readonly cents: number) {}
}

export const round = (value: number) => Math.round(value);