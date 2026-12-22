# c55-toolchain

TI TMS320C55x DSP（C5501/02/09/10、C5505/15/35 など）向けの、オープンソースのビルドツールチェインです。
Linux・macOS・Windows で同じように動き、TI のツールは必要ありません。

| ツール | 役割 |
|---|---|
| `c55-cc` | C コンパイラ兼ドライバ（C99 の大部分、TI の intrinsic） |
| `c55-as` | アセンブラ（TI ニーモニック構文） |
| `c55-ld` | リンカ（TI の `.cmd` ファイル） |
| `c55-ar` `c55-nm` `c55-size` `c55-objdump` | ライブラリ管理、シンボル、サイズ、逆アセンブル |
| `c55-dis` | シンボルのないバイナリ・HEX・ブートイメージの逆アセンブラ |
| `c55-objcopy` | Intel HEX、S-record、バイナリ、ブートテーブルの出力 |
| `c55-sim` | 命令セットシミュレータ |
| `c55-ti` | `cl55` `hex55` などの TI のコマンド名とオプションで使う互換コマンド |

オブジェクト形式は TI COFF2、呼び出し規約は TI のラージモデルに合わせています。
標準 C ライブラリはツールに内蔵されています。外部クレートへの依存はありません。

```sh
cargo build --release          # Rust 1.74 以降
export PATH="$PWD/target/release:$PATH"

c55-cc examples/hello/hello.c -o hello.out
c55-sim hello.out
# Hello from the C55x! pi = 3.14159, sizeof(long) = 2 words

c55-cc -mcpu=c5515 examples/hello/hello.c -o hello.out
c55-objcopy -O boot-c5515 hello.out hello.bin
```

**実機ではまだ動作を確認していません。** 検証はすべてシミュレータと TI の公開資料・ライブラリとの比較によるものです。
何を確認済みで何が未確認かは [docs/verification.md](docs/verification.md) にまとめています。

ドキュメント: [docs/README.md](docs/README.md)

## ライセンス

[MIT ライセンス](LICENSE)です。
命令符号化のテストデータの出典は [tests/vectors/README.md](tests/vectors/README.md) にあります。
Texas Instruments とは無関係のプロジェクトです。TMS320C55x は Texas Instruments の商標です。
