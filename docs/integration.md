# ホストへの組み込み

## 接続単位

v0.3.0 は Rust ライブラリ、単発 JSON CLI、任意の MCP stdio から利用できます。隣のディレクトリにチェックアウトした場合の指定例です。

```toml
[dependencies]
growth-core = { path = "../growth-core", version = "=0.3.0", default-features = false }
```

ホストが認証済みの利用者と作業から `Scope { app, project, skill }` と専用DBを選択します。異なる条件やモデルに適用範囲を広げる場合は範囲を分けて改めて検証します。認証情報、会話や制作資産はホストの管理領域に置きます。

初回は [Setup](../src/model.rs) にアプリ固有原則、方針と初期判断を設定し、`Core::create(path, &setup)` で新規作成します。再接続は `Core::open(path, &scope)`。新規DBの初期判断はホストが決める基準版です。既存DBの初期判断を上書きする操作はありません。

## Rust の接続例

```rust
use growth_core::{Adapter, Core, Input, Judge, Planner, Runner};

fn dispatch(
    core: &mut Core, planner: &dyn Planner, runner: &dyn Runner,
    judge: &dyn Judge, input: Input,
) -> Result<String, String> {
    let adapter = Adapter::new(planner, runner, judge);
    core.run(&adapter, input)
        .map(|v| v.to_string())
        .map_err(|_| "Operation rejected".into())
}
```

[複数世代を扱う例](../tests/labels.rs)と[分野ごとに実行・審査を交換する例](../tests/support/mod.rs)を参照してください。各役割は別のデータを使います。

| 役割 | 契約 |
|---|---|
| `Planner::plan` | 3原則、追加原則、目標、保護項目、直近の棄却・復元済み判断、現行判断、観察を参照して仮説と次の判断を提案。確認例や投票は渡されません。 |
| `Runner::run` | 事例IDと判断に基づき作業用コピーから `Artifact { input, output, evidence }` を作成します。判断をコマンドとして実行せず、固定コードで権限と入力を検証します。 |
| `Judge::judge` | `BlindPair { input, a, b }` だけを受け取り、両方に同じ検査を適用します。`Ballot` は評価器版、単位、A/Bそれぞれの非負整数損失と全保護キーの真偽を含みます。 |
| 基幹 | 提案の妥当性、試行予算、ランダム割り当て、左右入替、改善幅、保護条件、競合、採用・復元を管理します。 |

### 評価に必要な条件

- 元の入力・乱数・作業環境を固定します。両版で同じ匿名入力を使い、確認例には提案に使っていない別の入力を割り当てます。各入出力は空白のみを除き各1 MiB以下。証拠IDは4成果物で異なるものを使います。
- 版名、候補名、作成者、採点履歴、ファイル名などを成果物や入力から取り除きます。評価者に提案者と同じ会話、ファイル、ログやDBへのアクセスを与えません。外部審査を使う場合も左右の各回を独立させます。
- アダプタは信頼境界内です。Rust の役割分割はOSの隔離を提供しません。審査側を独立させ、成果物・証拠・採点者の真正性を確認する責任はホストにあります。
- `adapter.estimate` には提案1回、生成最大4回、採点最大4回を合わせた上限を入れます。既定は8192 KiB、0トークン、0マイクロ米ドルです。メモリは試行単位、試行数・トークン・費用は目標版単位で事前予約します。中断時も予約は返却しません。
- `timeout_ms` は提案と比較にそれぞれ適用します。基幹はコールバックの前後で期限を調べます。無応答の外部呼び出しの中止、メモリ・費用の実消費上限はホスト側で強制してください。

### MCP 接続

Cargo の `mcp` 機能を有効にすると、ホストで次の関数を使えます。

```rust
use growth_core::{Adapter, Core, mcp};
fn serve(core: &mut Core, adapter: &Adapter<'_>) -> std::io::Result<()> {
    mcp::serve(std::io::stdin().lock(), std::io::stdout().lock(), |input| {
        core.run(adapter, input).map_err(|_| "Operation rejected")
    })
}
```

1プロセスを1範囲に固定し、AIに公開するのは [API 2 の操作](ai.md) に限ります。審査担当にはこのツールを渡しません。読み取り専用の役割にはホストが `Request` の種類を照合して許可します。

## 標準CLIのホスト設定

`growth-core profile-schema` で設定スキーマを取得できます。[サンプル設定](../tests/data/profile.json) に従い、管理者が1 MiB以下のUTF-8 JSONを用意します。プロファイルはホスト専用です。AIのリクエストから変更できません。

| キー | 内容 |
|---|---|
| `setup` | 案件の範囲、追加原則、初期判断、目標、権限、評価条件、予算 |
| `rules` | 任意。現在の判断 `from` と観察種別 `kind` に応じた候補。既に棄却した案を避けます。 |
| `cases` | 再現・確認の2件。各事例に `case_id`、匿名化した固有の `input`、正解となる `reference` を指定します。 |
| `outputs` | 任意。各事例と判断の組に対する `output` と `evidence`。未登録の判断は比較できないので保留です。 |

CLI は固定の成果物を再生し、審査コードがその場で採点します。`reference` と `output` は `values`（文字列の配列）と `protected`（保護キーごとの実際の文字列）です。位置ごとの不一致と不足・余剰を損失とし、保護属性の値を照合します。未知の候補に対して新しい出力を生成するには、組み込みホストで `Runner` を実装します。

```text
growth-core init DB_PATH PROFILE_PATH
growth-core call DB_PATH PROFILE_PATH
growth-core mcp DB_PATH PROFILE_PATH
growth-core restore DB_PATH PROFILE_PATH GENERATION REASON
```

CLIの初期化時に設定を再シリアライズしてDBに固定します。再接続では `Core::open_bound` が内容を確認します。通常の `Core::open` からはこのDBを開けません。設定には秘密情報、会話、制作資産を入れず、保管領域のアクセス権を制限してください。

## 移行

| v0.2.x | v0.3.0 |
|---|---|
| JSON API 1 | API 2、入力は `{"api":2,"request":...}`。新しい定義は `growth-core schema` で取得 |
| `initial`、`steps` の操作列 | `initial` は判断オブジェクト。提案と結果では `judgement`。差分は位置からフィールド名へ変更 |
| `Adapter::measure`、`measurements` | 役割別の3つのトレイト。標準CLIの設定は `cases` と `outputs` |
| DB 1・2 | DB 3。旧形式の採用記録は引き継がない |

1. 全ワーカーを終了し、旧バイナリ、設定、閉じたDBを案件ごとに保管します。旧DBの `user_version` を手動で書き換えないでください。
2. 新規の空きパスにDB 3を作ります。既存の操作列の機械処理はホストのコードとテストへ移します。管理者が確認した初期判断を基準版とします。
3. 旧DBの経験はホストの `Core::legacy_observations(path, &scope, after, limit)` で読み取り専用で参照できます。初回は `after=0`、件数は1〜50。次回は最終シーケンス番号を渡します。原則と範囲を照合し、訂正を含む元の観察を返します。
4. 旧候補・承認・操作列を直接有効化する経路はありません。再利用する判断は新しい根拠に基づいて提案し、盲検比較を通してください。旧データの自動インポートは行いません。

## 運用と復旧

- 利用者の決定後にホストが `approve_policy(expected_revision, &policy, reason)` で目標版を追加します。予算が新しくなり、旧目標版の未採用候補は無効になります。現行判断の妥当性は目標変更時にホストが確認してください。
- `Core::report(version)` でホストだけが審査票と新旧の対応を参照できます。`rollback(generation, reason)` は同じ目標版に属する採用済みの親へ戻します。復元も1つの世代として記録します。
- 中断後は他のワーカーの停止を確認して `recover_interrupted(reason)` を呼びます。実行中だった提案と比較を停止扱いにし、暗黙の再実行を防ぎます。
- DBは平文SQLiteです。復元はコピーに対して `PRAGMA integrity_check` を実行し、範囲・世代・有効版を確認してから切り替えてください。基幹が使えない場合は既存機能で継続し、未確定の候補は使いません。
