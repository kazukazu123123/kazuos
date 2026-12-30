# 開発と検証

## 環境

リポジトリのルートで作業する。rustup が `rust-toolchain.toml` の nightly、rust-src、llvm-tools、rustfmt、clippy、2 つのターゲットを選ぶ。初回はツールチェーンと crates.io の取得が必要。開発ツールは Rust であり、外部の FAT ユーティリティやシェルスクリプトは不要。

| ホスト | 必要なもの |
| --- | --- |
| Windows x64 | rustup (MSVC)、Visual Studio Build Tools の C++ と Windows SDK、QEMU for Windows。PATH 外の `C:\Program Files\qemu` も検索する |
| Linux x86-64 | rustup、ホストリンカ、QEMU、OVMF。Debian 系のパッケージ例は `build-essential qemu-system-x86 ovmf`。Linux での実行は未確認 |

```sh
rustup show active-toolchain
rustup target list --installed
cargo -Z help
cargo check --workspace
```

ターゲットが不足していたら `rustup target add x86_64-unknown-uefi x86_64-unknown-none`。確認環境は Windows x64、Cargo 1.102.0-nightly、QEMU 11.1.0。nightly は日付固定ではない。

## コマンド

```sh
cargo os-build
cargo os-build --release
cargo os-run
cargo os-run --release
cargo os-run --memory 1024 --cpus 4
cargo os-run --headless
cargo os-run --smoke --timeout 30
cargo os-test
cargo os-test --release --memory 256 --cpus 2
cargo os-image
cargo os-image --release
```

- `.cargo/config.toml` の alias は `cargo -Zscript scripts/os.rs <action>` を実行する。埋め込み manifest と共通の Rust モジュールを使い、引数はそのままスクリプトに渡す。Cargo Script 自身のコンパイルキャッシュは Cargo 管理下にある。
- build は UEFI、init、desktop と各 GUI アプリ、kernel をコンパイルする。通常出力は `target/x86_64-unknown-uefi/<profile>/bootloader.efi` と `target/x86_64-unknown-none/<profile>/` の `init`、`desktop`、`notes`、`calculator`、`paint`、`taskmgr`、`kernel`。ユーザー ELF は `apps/build.rs` から共有の `crates/runtime/user.ld` と large code model を使用する。既製 core と code model が異なるためユーザー ELF は LTO を切る。描画負荷を抑えるため debug でも desktop と GUI アプリは最適化する。GUI の ASCII 字形は `crates/gui/src/font.rs` に収録した X11 7x14 ビットマップ（public domain）。ホストのフォントは不要。単独の `cargo build -p init` ではなく os-build を使う。テスト用 ELF は `target/os-tests/` に分離する。
- image は `target/os/<profile>/kazuos.img` に単一 FAT ボリュームを作る。GPT なしの raw 形式。中身は `EFI/BOOT/BOOTX64.EFI`、`KERNEL.ELF`、`INITRD.CPIO`。最後のファイルは `scripts/image.rs` が作る非圧縮 newc アーカイブで、`bin/init`、`bin/desktop`、`bin/notes`、`bin/calculator`、`bin/paint`、`bin/taskmgr` を含む。ブート ABI 3 のローダー、カーネル、アーカイブはセットで再生成する。run/test は別途 VM 専用イメージを作るので image の事前実行は不要。
- run は q35、512 MiB、1 vCPU が既定。メモリ指定は MiB 単位、最小 128。複数 CPU を列挙しても実行は BSP のみ。headless は画面を隠すだけで GOP とデスクトップは残す。smoke はヘッドレスで READY 行を確認後にその子 VM だけを停止する。通常の run は自動終了しない。
- シリアルと VARS は `target/os/<profile>/vm-<pid>-<時刻>/serial.log` と `vars.fd`。起動時にパスを表示する。VM が正常終了したら使い捨ての boot.img だけを除去する。test と smoke の既定期限は各 VM 45 秒。通常 run にも `--timeout 秒数` を指定でき、期限到達は失敗として扱う。

## ファームウェア

CODE は pflash unit 0 の読み取り専用、VARS は VM ごとに新規コピーして unit 1 に接続する。`-bios` は使わない。ファームウェアは QEMU 本体隣の share、Linux の /usr/share/OVMF、/usr/share/edk2/x64 などを検索する。自動検出できなければ次のように指定する。CODE と VARS は同系列かつ同じサイズ構成のペアを選ぶ。

```text
cargo os-run --qemu "C:\Program Files\qemu\qemu-system-x86_64.exe" --code "C:\Program Files\qemu\share\edk2-x86_64-code.fd" --vars "C:\Program Files\qemu\share\edk2-i386-vars.fd"
cargo os-run --qemu /usr/bin/qemu-system-x86_64 --code /usr/share/OVMF/OVMF_CODE_4M.fd --vars /usr/share/OVMF/OVMF_VARS_4M.fd
```

## テストと切り分け

1. `cargo test --workspace` はホスト上で ELF の切り詰め、不正な範囲・権限・エントリ、CPIO の切り詰め・重複・不正フィールド、GUI ライブラリのクリッピングと合成などを検査する。カーネル実行ではない。
2. `cargo os-test` は指定構成と 1024 MiB / 4 vCPU（重複なら 256 MiB / 1 vCPU）で起動する。ブート情報、物理ページの重複・解放と予約保護、マップ・変換・解除と権限、ヒープの解放・整列・容量超過、タイマー割り込み・単調時刻、GOP の描画読み戻しを確認する。
3. スレッドのプリエンプション、sleep と join、Mutex 競合、セマフォ通知、別 CR3 での ELF 実行と IPC、終了後のフレーム数を検証する。テスト VM の QMP は子プロセスの標準入出力に限定する。`KAZUOS INPUT READY` の後、画面中央から (-40, -48) へ移動してランチャーの Notes をクリックし、A の押下と解放、マウス移動 (12, -7)、左ボタンの押下と解放を送り、ゲストが IRQ と `/dev/input/*` 経由で照合する。Notes への物理キー配送に加えて、テスト版コンポジタ内で入力イベントを生成し、ドラッグ、閉じる、ランチャーの押下キャンセルと再表示、タスクバーの順序とページ送り、電卓の 7 * 6 = 42 の字形、最小化、Paint の線、フォーカス移動を検証する。Task Manager の保護行、End task による Paint の終了、再起動時の PID 変更・描画初期化、古い PID での終了拒否、全アプリ終了時のメモリ回収も確認する。さらに idle / init の表示、同じ ELF の複数起動と独立した描画・CPU ticks、Task Manager の二重起動拒否と終了後の再取得、旧上限（一般 7 枠）を超える 12 クライアントと Task Manager の同時起動を検査する。デスクトップの表示確認は GOP の読み戻し、終了後は共有ページも含む物理フレーム数で判定する。入力が欠けたら同じ VM ディレクトリの `qmp.log` と `serial.log` を確認する。
4. 専用 VM は最初に Ring 3 のカーネル領域読み出しで #PF（エラー 5）を発生させる。該当プロセスだけを回収して入力テストまで続行した後、スーパーバイザから RX コードに書き込む。この VM だけは `[ERROR] user exception 14` と `[ERROR] page fault` が期待値。ベクタ 14、エラー 3、CR2、RIP が一致する場合のみ成功。各 VM で専用の PASS 行と isa-debug-exit の終了コード 33 の両方が必要。

起動しない場合は serial.log を確認する。UEFI ロゴのままなら非 Secure Boot のペアとブートパスを確認する。ELF のエラーなら通常の os-build で再リンクする。カーネルの panic / 例外では phase と RIP、ページフォルトなら CR2 と権限を確認する。低速環境では進捗を見てタイムアウトを延ばす。実行中の別の QEMU を停止する必要はない。
