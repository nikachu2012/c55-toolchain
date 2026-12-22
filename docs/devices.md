# 実機向けの設定

実機での動作は未確認です。使う前に、データシートで番地と大きさを確かめてください。

## 内蔵メモリマップ

| `-mcpu` | DARAM（バイト） | SARAM（バイト） |
|---|---|---|
| `c5509a` | 0x000200–0x00FFFF | 0x010000–0x03FFFF |
| `c5510` | 0x000200–0x00FFFF | 0x010000–0x04FFFF |
| `c5515`（C5505/35 も） | 0x000200–0x00FFFF | 0x010000–0x04DFFF |

- 0x000200 より下は、メモリマップトレジスタと ROM ブートローダの作業領域です。
- C5515 の SARAM 末尾 8 KB は ROM ブートローダが使います。起動後は自由に使えます。
- 外部メモリは含みません。`c55-cc --print-cmd c5510 > my.cmd` で書き出し、範囲を足してください。

## 割り込みベクタ

プログラムに `vectors` セクションが無ければ、リセットで `_c_int00` に進み、それ以外は停止するベクタを自動でリンクします。
自分で用意する例は `examples/device/vectors.asm` です。

ベクタは 256 バイト境界に置きます。リセット後のベクタの位置は起動方法で決まるので、割り込みを使う前に IVPD と IVPH へ
「ベクタのバイトアドレス >> 8」を書き込みます。

```c
extern far void vectors(void);                       /* アセンブリの _vectors */
unsigned page = (unsigned)((unsigned long)vectors >> 8);
*(volatile unsigned *)0x49 = page;                   /* IVPD */
*(volatile unsigned *)0x4a = page;                   /* IVPH */
```

割り込み関数は `interrupt void f(void)` と書きます。使うレジスタを保存し、CPU の状態を C の前提に戻してから本体を実行します。

## ROM ブートローダ

```sh
c55-objcopy -O boot-c5515 app.out app.bin
c55-objcopy -O boot-c5510 --reg 0x1C00=0x2000 --delay 1000 app.out app.bin
```

- `--reg 番地=値` は読み込み前に設定する I/O レジスタ、`--delay サイクル` は待ち時間で、書いた順に処理されます。
- ワードアドレス 0x0100 より下へのロードは避けてください（ブートローダの作業領域です）。
- 出力はバイト列そのものです。EEPROM への書き込み方やバイト順は、起動方式に合わせてください。

| 形式 | 項目の幅 | セクションの長さ・番地 | 詰め物 | 根拠 |
|---|---|---|---|---|
| `boot-c5510` | 32 ビット | バイト数・バイトアドレス | ワード境界に合わせる | [SPRA375](https://www.ti.com/lit/pdf/spra375)、[SPRA763](https://www.ti.com/lit/pdf/spra763) |
| `boot-c5515` | 16 ビット（番地は 32） | ワード数・ワードアドレス | 番地とデータで 64 ビットの倍数 | [SPRABD7](https://www.ti.com/lit/pdf/sprabd7) |

- 暗号化イメージには対応していません。
- SPRABD7 の表では、レジスタ設定の個数の範囲が「1 以上」と書かれていますが、C5517 を使う市販機器の起動イメージに
  0 個のものがあります。`--reg` と `--delay` を省くとこの形になります。
