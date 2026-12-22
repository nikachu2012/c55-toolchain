# テストデータの出典

- `encodings.tsv`: TI のアセンブラ（cl55 4.4.1）が出力したリストファイルから、命令と機械語の組を一つずつ取り出し、
  重複を除いて並べ替えたものです。リストファイルは公開リポジトリ
  [jwestmoreland/eZdsp-DBG-sim](https://github.com/jwestmoreland/eZdsp-DBG-sim) にあり、下の MIT ライセンスで配布されています。
- `semantics.tsv`: TI の命令セット資料 SPRU374G の実行例にある、実行前後のレジスタとメモリの値です。

## eZdsp-DBG-sim のライセンス

```
MIT License

Copyright (c) 2018 JOHN C WESTMORELAND

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

```
