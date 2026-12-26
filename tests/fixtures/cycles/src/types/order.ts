// Sem `type`, mas usado so como tipo: o compilador elimina o import.
import { User } from './user';
export interface Order { owner: User }
