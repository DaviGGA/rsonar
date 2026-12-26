//! Relatório em JSON, para scripts e pipelines.

use super::Report;

pub fn render(report: &Report<'_>) -> Vec<u8> {
    // O modelo só tem mapas com chaves de texto e números finitos: não há o que falhar.
    let mut json = serde_json::to_vec(report).expect("o modelo do relatório é serializável");
    json.push(b'\n');
    json
}
