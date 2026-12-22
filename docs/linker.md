# c55-ld: リンカ

```
c55-ld [オプション] ファイル.obj... [ファイル.cmd] [-l名前]
```

普通は `c55-cc` から呼び出せば十分です。

| オプション | 意味 |
|---|---|
| `-o FILE` / `-m FILE` | 出力 / リンクマップ |
| `-e SYM` | エントリポイント |
| `-c` / `-cr` | 変数の初期値を実行時に `.cinit` からコピー / ローダに任せる |
| `-stack N` `-sysstack N` `-heap N` | サイズ（バイト） |
| `-l NAME` `-L DIR` | ライブラリと検索パス（環境変数 `C55X_C_DIR`、`C55_LIB` も見ます） |
| `-u SYM` | シンボルを強制的にリンク |
| `--defsym N=V` | 絶対値シンボル |
| `-j` | 参照されない `.clink` セクションも残す |
| `-s` | シンボルを削る |

## コマンドファイル

TI の `.cmd` の書式です。**アドレスと長さの単位はバイト**です。

```
-c
-stack 0x1000
MEMORY
{
    DARAM: origin = 0x000200, length = 0x00FE00
    SARAM: origin = 0x010000, length = 0x030000
}
SECTIONS
{
    vectors  > SARAM, align = 256
    .text    > SARAM
    .cinit   > SARAM
    .const   > DARAM | SARAM         /* 先に空いているほう */
    .bss     > DARAM | SARAM
    .stack   > DARAM
    .sysstack > DARAM
    mine: { a.obj(.text) *(mine) _mine_end = .; } > SARAM
}
```

- 書かれていないセクションは、空いている場所に自動で置きます。
- `>> A | B` は、収まらないときに入力セクション単位で複数の領域へ分けます。コンパイラは定数と変数を
  一つずつ別のセクション（`.const:_名前`、`.bss:_名前`）に置くので、変数単位で分かれます。
  入らなかった大きいものの後ろに、入る小さいものがあれば先に詰めます。`.cmd` では今までどおり `.const` `.bss` と書けば全部を指します。
- `align(n)` は開始番地を、`palign(n)` は開始番地と大きさの両方を n バイトの倍数にします。
- データのセクションは 64K ワードのページをまたがないように置きます。
- `.stack` と `.sysstack` は同じ 64K ワードのページに置いてください（SP と SSP は上位 7 ビットを共有します）。
- 定数だけの代入は絶対値、`.` を含む代入はセクション内の位置になります。
- `load =` と `run =` を分けられます。`UNION` には対応していません。
- 部分リンク（`-r`）には対応していません。

内蔵ファイルを出発点にできます:

```sh
c55-cc --print-cmd c5509a > my.cmd
c55-cc main.c my.cmd -o main.out
```

## リンカが定義するシンボル

C からは次の名前で参照できます（アセンブリでは先頭に `_` が増えます）。

`__text__` `__etext__` `__data__` `__edata__` `__bss__` `__end__` `__cinit__` `__pinit__`、
およびアセンブリ名の `__STACK_END`（`.stack` の終わり）と `__STACK_SIZE` `__SYSSTACK_SIZE` `__SYSMEM_SIZE`（単位はバイト）。

## リンクマップ

`-m` のマップは TI のリンカと同じ並び（`MEMORY CONFIGURATION`、`SECTION ALLOCATION MAP`、`GLOBAL SYMBOLS`）です。
シンボルの一覧は、TI と同じく名前順とアドレス順の二つがあります。
TI のマップを読むスクリプトの多くは、そのまま使えるはずです。

## TI のオブジェクトとの相互利用

TI のコンパイラ（COFF2、ラージモデル）が作ったライブラリをリンクできます。
v4.4 の `rts55x.lib` とリンクして動くことを確認しています（[verification.md](verification.md)）。
スモールモデル、ヒュージモデル、ELF 形式のオブジェクトは対象外です。
