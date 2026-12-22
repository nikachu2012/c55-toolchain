# はじめに

## 必要なもの

- Rust 1.74 以降（`cargo`）。ほかに必要なライブラリやツールはありません。
- 乱数テストを動かす場合だけ Python 3、CMake 連携を使う場合だけ CMake 3.16 以降。

## ビルド

```sh
cargo build --release
cargo test --release
```

`target/release/` に `c55-cc` などの実行ファイルができます。ヘッダ・起動処理・標準ライブラリ・
リンカコマンドファイルは実行ファイルに埋め込まれているので、好きな場所へコピーするだけで使えます。
`cargo install --path .` でも導入できます。

Windows 用の実行ファイルを Linux で作る例:

```sh
rustup target add x86_64-pc-windows-gnu      # mingw-w64 のリンカが必要
cargo build --release --target x86_64-pc-windows-gnu
```

## 最初のプログラム

```c
#include <stdio.h>

int main(void)
{
    printf("hello\n");
    return 0;
}
```

```sh
c55-cc hello.c -o hello.out      # コンパイル、アセンブル、リンク
c55-sim hello.out                # シミュレータで実行。終了コードは main の戻り値
c55-objdump -d hello.out         # 逆アセンブル
c55-cc -S hello.c -o hello.asm   # 生成されたアセンブリを見る
```

`main` の戻り値がそのまま `c55-sim` の終了コードになるので、ユニットテストにも使えます。

## C55x で気をつけること

- **`char` は 16 ビット**で、`sizeof(char)`、`sizeof(int)` はどちらも 1 です。`sizeof` の単位は 16 ビットのワードです。
- `int` は 16 ビット、`long` は 32 ビット、`long long` は 40 ビットです。
- `double` は `float` と同じ 32 ビットです。
- `uint8_t` や `int64_t` はありません。通信データなど 8 ビット単位のデータは自分でパック・アンパックします。

## 例

| ディレクトリ | 内容 |
|---|---|
| `examples/hello` | `printf` |
| `examples/fir` | 飽和積和 intrinsic を使う FIR フィルタ。内側のループは `RPT` と `MACM` になります |
| `examples/asm` | C から呼ぶアセンブリ関数 |
| `examples/device` | 実機向け: タイマ割り込み、I/O レジスタ、割り込みベクタ |
| `examples/cmake` | CMake プロジェクト |

```sh
c55-cc examples/asm/main.c examples/asm/squares.asm -o demo.out && c55-sim demo.out
```

## CMake

`cmake/c55x.cmake` がツールチェインファイルです。

```sh
cd examples/cmake
cmake -B build -G Ninja -DCMAKE_TOOLCHAIN_FILE=../../cmake/c55x.cmake -DC55_ROOT=/path/to/tools
cmake --build build
ctest --test-dir build      # シミュレータで実行
```

- `C55_ROOT`: ツールのあるディレクトリ。環境変数でも指定でき、省略すると `PATH` から探します。
- `C55_CPU`: 内蔵メモリマップの名前（`sim`、`c5509a`、`c5510`、`c5515`）。

自分の `.cmd` を使うときは `target_link_options(app PRIVATE ${CMAKE_SOURCE_DIR}/app.cmd)` とします。
