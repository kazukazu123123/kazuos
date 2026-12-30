# KazuOS

Rust nightly で作る x86-64 / UEFI 専用のデスクトップ OS。**Ring 3 のデスクトップから 4 つの GUI アプリを個別に起動**できる。ウィンドウ数に固定の上限はなく、同時に開ける数は物理メモリで決まる。独自のモノリシック寄りカーネルにメモリ管理と割り込み処理を置き、画面合成・ウィンドウ管理・入力配送はユーザー空間で実行する。旧 [KazuOS](https://github.com/kazukazu123123/kazuos-legacy) の ABI や他 OS とのバイナリ互換性は前提にしない。

## 起動する

rustup、ホストの Rust 用リンカ、QEMU x86-64、対応する非 Secure Boot 版の OVMF CODE / VARS を用意し、リポジトリのルートで実行する。

```sh
cargo os-build
cargo os-run
```

初期化ログから格子柄の壁紙と中央の KazuOS ランチャーに切り替わったら起動完了。シリアルには初回描画後に **KazuOS READY** が出る。画面なしで起動を確認するには `cargo os-run --smoke`。終了は QEMU ウィンドウを閉じる。

### デスクトップの使い方

| 操作 | 動作 |
| --- | --- |
| タスクバーの KazuOS または左 Windows キー | ランチャーを手前に出す |
| F1 / F2 / F3 | Notes / Calculator / Paint をそれぞれ新しいプロセスで開く |
| F4 / Ctrl + Shift + Esc | Task Manager を開く。既に起動中なら復元して手前に出す |
| タイトルバーをドラッグ | ウィンドウ移動。アプリは右端の赤い x で閉じる |
| タスクバーのアプリ名 | 手前なら最小化、それ以外なら表示・復元 |
| Alt + Tab / Alt + F4 | 表示中のアプリを切り替え / 閉じる。ホスト側に捕捉される場合はマウスを使用 |
| タスクバーの ^ / v（狭い画面のみ） | 前 / 次のページに切り替え |

`kazuos-legacy` のデスクトップを現行の Ring 3 環境に移植。ランチャーでアプリ名をクリックすると開く。タスクバー右端の `up` は起動からの経過時間。

Notes は US 配列での ASCII 追記・改行・末尾削除（最大 1024 バイト）。Calculator は整数の四則演算。Paint は色を選び左ドラッグで描く。**保存機能はない**。最小化では PID と内容を保持し、閉じるとプロセスを終了する。再起動は新しい PID と初期状態で始まる。

Task Manager は PID、メモリ（KiB）、CPU ticks、名前を約 1 秒ごとに更新する。CPU ticks はスケジューラが積算した実行時間（3,579,545 ticks/秒）で、入力待ちなどで実行されない間は増えない。行を選んで **End task** を押すと、未保存の内容も含めてそのアプリを終了する。`idle`（PID 0）、`init`（PID 1）、`desktop`（PID 10）、`taskmgr` はこのボタンの対象外。

各 `apps/{init,desktop,notes,calculator,paint,taskmgr}` は別の Cargo パッケージと ELF。`init` がデスクトップの起動を要求し、セッション終了まで常駐する。`idle` は実行可能な他のスレッドがないときに待機するカーネルスレッド。

Notes・Calculator・Paint は合計 7 個まで同時に開ける。同じアプリを複数開くとタイトルとタスクバーに `#PID` が付く。既存のウィンドウに戻るにはタスクバーをクリックする。別に Task Manager 専用の 1 枠を確保している。

```sh
cargo os-test
cargo os-image --release
```

起動・スケジューリング・プロセス分離・IPC・共有バッファ・PS/2 の自動入力・GUI 操作を 2 構成で検証し、別 VM で Ring 3 とカーネルの保護違反を検査する。配布用の起動イメージは `target/os/release/kazuos.img`。実機用インストーラではない。

## 読む順番

1. [開発環境・コマンドとトラブル対応](docs/BUILDING.md)
2. [実装済みの構造、ブート ABI と制約](docs/ARCHITECTURE.md)
3. [今後の計画](docs/ROADMAP.md)
4. [変更時の規則](AGENTS.md)
