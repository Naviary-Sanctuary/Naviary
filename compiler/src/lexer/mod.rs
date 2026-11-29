#[expect(
    clippy::module_inception,
    reason = "keep the public lexer::lexer::Lexer path"
)]
pub mod lexer;
pub mod token;
