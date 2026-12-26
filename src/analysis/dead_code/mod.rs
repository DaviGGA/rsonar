//! Métrica 4.9: código aparentemente não utilizado ou inacessível.
//!
//! - [`symbols`]: imports, variáveis, funções, classes e tipos sem uso no próprio arquivo.
//! - [`mod@unreachable`]: comandos depois de um desvio incondicional.
//! - [`exports`]: exportações e módulos sem uso no projeto inteiro.
//!
//! Os dois primeiros são afirmações: a análise semântica enxerga todos os usos possíveis. O último é
//! sempre uma suspeita, porque quem usa o módulo pode estar fora do projeto.

pub mod exports;
pub mod symbols;
pub mod unreachable;
