export const open = (name: string) => import('./page').then(({ page }) => [name, page]);
