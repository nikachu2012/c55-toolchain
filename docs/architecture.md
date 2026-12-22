# 実装の構成

Rust のクレート 1 個（`c55-toolchain`、ライブラリ名 `c55`）で、外部クレートは使いません。各コマンドは `src/cli.rs` を呼ぶだけの薄い実行ファイルです。

```
C ──cc/pp──▶ トークン ──cc/parse──▶ 構文木 ──cc/gen──▶ 中間表現
   ──cc/opt, cc/loops──▶ 中間表現 ──cc/code──▶ アセンブリ
アセンブリ ──asm──▶ COFF ──ld──▶ 実行形式 ──sim / objcopy──▶
```

| ファイル | 役割 |
|---|---|
| `src/isa_table.txt` | 全命令のビットパターンと構文。アセンブラ・逆アセンブラ・シミュレータの共通の情報源 |
| `src/isa.rs` `src/operand.rs` | 表の読み込み、メモリオペランドの符号化 |
| `src/asm.rs` `src/expr.rs` | アセンブラ、式 |
| `src/disasm.rs` | 命令の表示、`c55-objdump -d` |
| `src/dis.rs` | `c55-dis`: イメージの読み込みと、実行の流れをたどる解析 |
| `src/coff.rs` `src/ar.rs` | TI COFF2 とアーカイブの読み書き |
| `src/ld.rs` | コマンドファイル、配置、再配置、マップ |
| `src/hex.rs` | HEX とブートテーブル |
| `src/ti.rs` | TI のコマンド行の解釈（`c55-ti`） |
| `src/sim.rs` | シミュレータ |
| `src/cc/pp.rs` `parse.rs` `types.rs` `ast.rs` | C の前段 |
| `src/cc/ir.rs` `gen.rs` | 中間表現とその生成、呼び出し規約 |
| `src/cc/inline.rs` | 関数のインライン展開（大きさは `code.rs` の `measure` で実測） |
| `src/cc/opt.rs` `loops.rs` | 最適化 |
| `src/cc/code.rs` `intrin.rs` | 命令選択、レジスタ割り付け、のぞき穴最適化、intrinsic |
| `src/rt.rs`、`rt/` | 実行時ライブラリ、ヘッダ、内蔵 `.cmd` |

## 命令を足す・直す

`src/isa_table.txt` に 1 行加えると、アセンブラと逆アセンブラが対応します。動作は `src/sim.rs` の `exec` に書きます。
`tests/vectors/encodings.tsv`（機械語と命令）と `semantics.tsv`（実行前後の状態）に例を足してください。

## コンパイラの約束ごと

- 32 ビット値を入れたアキュムレータの bit 39–32 は不定です。40 ビットを見る命令の前で `opt.rs` の `guard_bits` が符号拡張を入れます。
- 同じ入力からは常に同じ出力を作ります。`src/cc/` では走査順の決まらない `HashMap` を使わないでください。
- `ARMS=1` では、メモリ参照の添字に使えるのは T0 だけです。
- シミュレータの実行は、アドレス計算と演算の二つの段階に分かれています。並列の組はどちらの段階でも変更前の値を読みます。

## テスト

```sh
cargo test --release                       # 単体の命令とツール全体
python3 tests/fuzz/run.py 0 1000 s         # 乱数プログラムと Python で求めた答えの比較
python3 tests/fuzz/loop.py 0 1000          # 乱数ループの -O0、-O2、-O3 の比較
```

`tests/c/` の期待値の一部（`library.txt`）は、期待どおりの C ライブラリの出力を固定したものです。
