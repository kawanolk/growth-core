# Growth Core

AI が経験から判断の仕方を改善するための Rust ライブラリです。判断スキルの改訂はすべて **Blind A/B テスト** を経て、現行版より優れた案だけが次の作業に反映されます。判断の根拠と失敗例は案件別の SQLite に残ります。

**v0.3.0**　·　JSON API 2　·　DB 3　·　Rust / CLI / MCP stdio　·　[Apache-2.0](LICENSE)

> v0.2.x からは入力形式、Rust のアダプタ、DB 形式が変わります。既存のDBを保存し、[移行手順](docs/integration.md#移行)を確認してください。

## 何を改善できるか

| 層 | 内容 | 変更方法 |
|---|---|---|
| L0 原則 | 判断原則、成功の測り方、実証による検証 | [3原則の原文](src/lib.rs)を保存し照合。AIによる変更は禁止 |
| L1 目標 | 案件の目的、指標、保護条件、許可範囲、予算 | 利用者の決定に基づいてホストが改訂 |
| L2 判断スキル | 原則をどう適用し、何を重視し、どの証拠から判断するか | 提案と盲検比較を経て改訂 |
| L3 経験 | 観察、成功、失敗、反例、計測値、証拠参照 | 訂正も別の事象として追記 |

L2 は `principle`、`goal`、`research` の3つの文章だけを保持します。実行処理、検査、合否判定はコードとテストが担当します。判断文に書かれた命令を基幹が実行することはありません。

## 改訂から採用まで

1. 現行版と候補版を使い、再現例と提案に使わなかった確認例で成果物を作ります。
2. 基幹が事例ごとに A/B を無作為に割り当てます。審査側に渡すのは匿名化した共通入力と2つの成果物です。
3. 同じ成果物を左右反転して再評価し、全4票がそろってから新旧を照合します。欠測や採点の不一致は保留します。
4. **両方の事例で**所定の改善幅を満たし、許容損失内で全保護項目を守った候補を採用します。同点や劣化は棄却します。

手動提案にも自動提案にも同じ採用条件を適用します。進行中の作業は開始時の版を使い続けます。復元できるのは既に採用された親版だけです。

## 試してみる

Rust 2024 Edition 対応のツールチェインと、同梱の SQLite をビルドできる C コンパイラを使います。

```sh
cargo build --locked --release
cargo test --locked --all-targets
```

以下はリポジトリ直下で実行する例です。DB名には未使用のパスを指定してください。[サンプル設定](tests/data/profile.json)は事前に生成した架空の成果物を使います。採点は比較時に実行します。

```sh
cargo run --quiet --locked -- init demo.db tests/data/profile.json
echo '{"api":2,"request":{"op":"begin","task":"t1"}}' | cargo run --quiet --locked -- call demo.db tests/data/profile.json
echo '{"api":2,"request":{"op":"process","observation":{"event":"e1","task":"t1","kind":"failure","version":1,"note":"defect","evidence":"test-1"}}}' | cargo run --quiet --locked -- call demo.db tests/data/profile.json
echo '{"api":2,"request":{"op":"resolve"}}' | cargo run --quiet --locked -- call demo.db tests/data/profile.json
cargo run --quiet --locked -- restore demo.db tests/data/profile.json 2 "unseen defect"
```

サンプルでは、先頭だけを見ていた判断を末尾まで確認する判断へ改訂します。再現例の損失は1から0、確認例は2から0に減ります。`process` は版2を採用し、`resolve` で新しい判断と採用理由を取得できます。`restore` 後は版1、世代3になります。

## 組み込み方法

- **Rust**　ホストが [Planner、Runner、Judge](src/model.rs) を別々に実装し、`Adapter::new` で接続します。モデルや実行環境は任意です。
- **JSON CLI**　`growth-core schema` で操作の入力形式、`growth-core profile-schema` でホスト設定の形式を取得できます。
- **MCP stdio**　`growth_core` ツールで同じ操作を呼び出せます。通信層は `cargo build --locked --lib --no-default-features` で外せます。

案件ごとに接続範囲とDBを分け、AIには操作用のインターフェースだけを渡してください。ホストが確認例の秘匿、出力の匿名化、審査側の隔離を担います。基幹はモデルの重みや自身のコードを更新しません。

## ドキュメント

- [設計と盲検比較の仕組み](docs/design.md)
- [AIエージェント向けの操作手順](docs/ai.md)
- [組み込み、移行、復旧](docs/integration.md)
- [テストと再現手順](docs/validation.md)
- [開発・公開ルール](AGENTS.md)

個別製品の設定や専用アダプタ、接続仕様書は接続先で管理します。

## ライセンス

Growth Core は [Apache License 2.0](LICENSE) のもとで公開しています。ライセンスの条件に従って、商用利用、改変、再配布ができます。再配布時の要件は [LICENSE](LICENSE) の第4条をご確認ください。
