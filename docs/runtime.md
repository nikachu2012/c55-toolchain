# 実行時ライブラリ

ソースは `rt/` にあり、ツールの実行ファイルに埋め込まれています。`c55-cc` はリンクのたびに必要な部分だけを取り込みます。

## 起動処理（`rt/src/boot.asm`）

`_c_int00` から始まり、XSP・XSSP の設定、CPU の状態の設定、`.cinit` による変数の初期化、
`main(0, 0)`、`exit` の順に進みます。

- `.bss` は 0 で埋めます。`#pragma DATA_SECTION` で別のセクションに置いた、初期値のない変数は対象外です。
  リンカの `>>` で `.bss` を複数の領域へ分けたときも、0 では埋めません（リンカが警告します）。
- 割り込みベクタの位置（IVPD、IVPH）は設定しません。[devices.md](devices.md) を参照してください。

## ヘッダ

`assert` `ctype` `errno` `float` `inttypes` `iso646` `limits` `math` `setjmp` `stdarg` `stdbool` `stddef` `stdint` `stdio` `stdlib` `string` `time`、
および `gsm.h`（ITU/ETSI 基本演算）、`c55x.h`（`_circ_incr`）、`c55sim.h`（シミュレータの機能）。

- 浮動小数点は 32 ビットだけです。`printf("%f")` もその精度で、余分な桁は正確な 2 進値を表示します。
- 加減乗除・比較・変換は最近接偶数丸めで、非正規化数は 0 として扱います。`math.h` の関数は最後の桁が違うことがあります。
- `iprintf` は整数だけの `printf` です。浮動小数点の変換処理をリンクしないので小さくなります。
- `clock()` はシミュレータ上で実行命令数を返します。

## 入出力の差し替え

標準入出力は次の 2 関数だけを通ります。既定ではシミュレータの機能を呼び、実機では何も起きません。
プログラム側で同じ名前の関数を定義すれば、UART などに切り替わります。

```c
int _c55_putchar(int fd, int c)      /* fd: 1 = stdout, 2 = stderr */
{
    uart_send(c);
    return c;
}

int _c55_getchar(void)               /* 終わりなら -1 */
{
    return uart_receive();
}
```

## ライブラリを使わない

`-nostdlib` を付けると何もリンクしません。整数の除算や浮動小数点演算も関数呼び出しになるため、
必要なら `c55-cc --write-lib rts.lib` で書き出したライブラリを明示的に渡してください。
補助関数の名前は TI のライブラリと同じ（`__divi`、`__addd` など）なので、TI の `rts55x.lib` で置き換えることもできます。
