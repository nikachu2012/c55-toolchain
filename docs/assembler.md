# c55-as: アセンブラ

```
c55-as [-o 出力.obj] [-I ディレクトリ] [-D 名前[=値]] [-l リスト] [-g] 入力.asm
```

TI のニーモニック構文を受け付けます。代数構文（`T0 = #1`）には対応していません。

```asm
        .cpl_on                 ; コンパイラの状態（CPL=1、ARMS=1）を仮定
        .arms_on
        .global _sum_squares
        .text
_sum_squares:
        MOV     #0, AC0
        BCC     done, T0 <= #0
        SUB     #1, T0
        MOV     T0, CSR
        RPT     CSR
        SQAM    *AR0+, AC0
done:   RET
```

- ラベルは 1 桁目から、命令は空白のあとに書きます。`;` から行末まではコメントです。
- 並列実行は `||` でつなぎます。
- 数値は `10`、`0x1F`、`1Fh`、`101b` など。式には C と同じ演算子が使えます。
- 分岐命令は、届く範囲でいちばん短い形を自動で選びます。

## ディレクティブ

| 種類 | 名前 |
|---|---|
| セクション | `.text` `.data` `.bss` `.sect` `.usect` `.asect` `.clink` |
| データ | `.word` `.int` `.short` `.half` `.long` `.xlong` `.int32` `.byte` `.char` `.string` `.pstring` `.cstring` `.float` `.xfloat` `.double` `.field` `.ivec`（符号なし版は `.uword` など） |
| 領域と境界 | `.align` `.even` `.space` `.bes` |
| シンボル | `.global` `.def` `.ref` `.set` `.equ` `.asg` `.eval` `.label` `.newblock` |
| 条件・反復 | `.if` `.elseif` `.else` `.endif` `.loop` `.break` `.endloop` |
| マクロ・構造体 | `.macro` `.endm` `.struct` `.endstruct` |
| ファイル | `.include` `.copy` `.end` |
| メッセージ | `.emsg` `.wmsg` |
| CPU の状態 | `.cpl_on` `.cpl_off` `.arms_on` `.arms_off` `.dp` |

- `.align n` の単位は、命令や `.ivec` を置くセクションではバイト、それ以外ではワードです。先頭の命令より前の `.align` も同じです。
- `.space` と `.bes` の大きさの単位は**ビット**です。
- `.bss 名前, ワード数[, ブロック[, 境界]]`、`名前 .usect "セクション", ワード数[, ブロック[, 境界]]`。
- `.ivec アドレス[, スタックモード]` は割り込みベクタ 1 個（8 バイト）です。スタックモードはリセットベクタで使い、`USE_RETA`、`NO_RETA`、`C54X_STK` のどれかです。

## アドレスの単位

コード（`.text` など命令を含むセクション）のラベルはバイトアドレス、データのラベルはワードアドレスです。
リンクマップと `c55-nm` はすべてバイトアドレスで表示し、マップではデータにワードアドレスを併記します。

## 注意

- **並列実行の検査は一部だけです。** 並列ビットを持たない命令の組み合わせはエラーにしますが、
  演算器やバスの競合（たとえば D ユニット ALU を二つ使う組）は検出しません。資料 SPRU374 の規則に従って書いてください。
- 特定のシリコンリビジョンの不具合（エラッタ）は検査も回避もしません。
- C54x 互換モード（`.c54cm_on`）は警告を出し、C55x として組み立てます。
