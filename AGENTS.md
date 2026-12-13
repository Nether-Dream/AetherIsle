# HermesAgent 项目补充规则

本文件补充本项目的 Rust 规则，其余修改、格式、文件头及 Workspace 约束继续遵循用户已提供的通用指令。

## Rust 显式模式匹配

- 本项目 Rust 代码严禁使用 `unwrap` 及其相关方法，包括 `unwrap_err`、`unwrap_or`、`unwrap_or_else`、`unwrap_or_default`、`unwrap_unchecked` 等。
- 禁止使用同类直接取值方法 `expect`、`expect_err`，以及 `?` 简化传播符。
- `Result`、`Option` 及其他需要按变体取值或分支处理的类型，必须使用模式匹配，并根据具体语义选择最合适的形式，不强制完整展开 `match`。
- 可选择 `match`、`if let`、`while let`、`let ... else`、`matches!` 或适用的解构模式；多分支处理、单分支处理、循环匹配、提前返回和仅判断匹配分别按场景选择，保留必要的错误与缺失值处理。
