# Growth Core

Growth Core は、AI が作業中に得た経験を次の依頼に生かすための Rust ライブラリです。改善案と現行手順を同じ条件で比べ、別の確認事例でも品質を維持できた手順を採用します。採用理由や失敗例は SQLite に残り、別のセッションから参照できます。

**v0.2.0**　·　JSON API 1　·　DB 2　·　Rust / CLI / MCP stdio　·　[Apache-2.0](LICENSE)

## 何が変わり、何を守るか

| 層 | 内容 | 変更方法 |
|---|---|---|
| L0 原則 | 長く使える判断原則、成功の測り方、実証による検証 | 原文を保存し、接続時に照合。AIからの変更は禁止 |
| L1 目標 | 案件の目的、指標、保護項目、予算 | AIが提案し、利用者の決定を受けてホストが改訂 |
| L2 スキル | 許可された操作の組み合わせと順序 | 比較試験に合格した候補を自動採用 |
| L3 経験 | 観察、失敗、成功、反例、測定結果 | 証拠への参照と一緒に追記。訂正後も元の記録を保持 |

たとえば、手順に一工程を加えて不具合が減っても、守るべき項目を壊した案は棄却します。測定が欠けていれば保留します。採用した新版は次の作業から使い、進行中の作業では開始時の版を維持します。

## 試してみる

Rust 2024 Edition に対応する Cargo と、同梱の SQLite をビルドできる C コンパイラを使います。以下はリポジトリ直下で実行する例です。

```sh
cargo build --locked --release
cargo test --locked --all-targets
```

[サンプル設定](tests/data/profile.json) には架空の操作列と事前測定値が入っています。次の例では、失敗を1件記録し、改善案の比較から採用、復元までを確認できます。DB名には未使用のパスを指定してください。

```sh
cargo run --quiet --locked -- init demo.db tests/data/profile.json
echo '{"api":1,"request":{"op":"begin","task":"t1"}}' | cargo run --quiet --locked -- call demo.db tests/data/profile.json
echo '{"api":1,"request":{"op":"process","observation":{"event":"e1","task":"t1","kind":"failure","version":1,"note":"defect","evidence":"test-1"}}}' | cargo run --quiet --locked -- call demo.db tests/data/profile.json
echo '{"api":1,"request":{"op":"resolve"}}' | cargo run --quiet --locked -- call demo.db tests/data/profile.json
cargo run --quiet --locked -- restore demo.db tests/data/profile.json 2 "unseen defect"
```

| 操作 | 確認できること |
|---|---|
| `begin` | 作業 `t1` は版1、手順 `["step-a"]` で開始 |
| `process` | 再現例の損失が1から0に減り、確認例も条件を満たすため版2を採用 |
| `resolve` | 次の作業で使う `["step-a","step-b"]` と採用理由を取得 |
| `restore` | ホストが版1へ復元。切替の履歴は世代3として残る |

## 組み込み方法

- **Rust**　接続先が [Adapter](src/model.rs) を実装し、手順の実行と独立した測定を担当します。基幹が比較、採否、履歴を管理します。
- **JSON CLI**　信頼されたホストが指定したルールと事前測定値を照合します。`growth-core schema` で操作の入力形式、`growth-core profile-schema` でホスト設定の形式を取得できます。
- **MCP stdio**　標準構成では `growth_core` ツールから同じ操作を呼び出せます。通信層が不要なら `cargo build --locked --lib --no-default-features` で外せます。

案件ごとに接続範囲とDBを分けてください。AIに渡すのは操作用のインターフェースだけです。DB、採点条件、確認事例、実行権限はホストが管理します。基幹はモデルの重みや自身のコードを更新しません。

## ドキュメント

- [設計と採用判断](docs/design.md)
- [AIエージェント向けの操作手順](docs/ai.md)
- [アプリへの組み込みと復旧](docs/integration.md)
- [テストと再現手順](docs/validation.md)
- [開発・公開ルール](AGENTS.md)

個別製品の設定や専用アダプタ、接続仕様書は接続先で管理します。ここには共通機能と架空データによるテストだけを置きます。

## ライセンス

Growth Core は [Apache License 2.0](LICENSE) のもとで公開しています。ライセンスの条件に従って、商用利用、改変、再配布ができます。再配布時の要件は [LICENSE](LICENSE) の第4条をご確認ください。
