# macime

Windows 上的输入法：打中文读懂拼音，打英文按 Tab 补全。打字的计算都在本机。

An input method for Windows that writes Chinese from pinyin and finishes English words as you type. Typing never leaves your PC.

## 安装

从 [Releases](https://github.com/WENGENG-boop/macime/releases/latest) 下载 `macime-setup-<版本>.exe`，运行，然后按 Win + 空格选“macime 拼音”。

- 需要 64 位的 Windows 10（1809）或 Windows 11。32 位的老程序里还不能用。
- 装在 `C:\Program Files\macime`，约 580 MB。用户词典、设置和密钥在 `%APPDATA%\macime`，卸载时会问要不要删。
- 安装包没有代码签名，Windows 可能会提示“已保护你的电脑”。

## 更新

每天问一次 GitHub 有没有新版本，有就通知一次；在设置的“关于”里点一下就装好。词库和模型没变时只下载几 MB。可以在同一页关掉。

## 开发

需要 Rust 和 Windows SDK。词库、模型和第三方文件不在仓库里：词库由 `tools/gen_data.py` 生成，英文模型由 `tools/train_en_lm.py` 训练，中文模型 [Evil-1](https://huggingface.co/tsubaki39/Evil-1) 下载到 `data/lm/evil-1.q8_0.gguf`，`third_party/` 要自己下载。

| | |
|---|---|
| `crates/engine` | 拼音、排序、英文预测 |
| `crates/tsf` | Windows 载入每个程序的 DLL，只转发按键 |
| `crates/ui` | 后台程序、候选条、设置窗口、更新 |
| `tools/install.ps1` | 把编译好的程序装到本机，开发时用 |
| `tools/release.ps1` | 做安装包，并发布到 GitHub |

发布新版本：改 `Cargo.toml` 里的版本号，提交并推送，然后

```powershell
tools\release.ps1 -Publish -Notes '第一条变化', '第二条变化'
```

## 用到的项目

[librime](https://github.com/rime/librime)（BSD-3）、[雾凇拼音](https://github.com/iDvel/rime-ice)（GPL-3.0）、[万象语言模型](https://github.com/amzxyz/RIME-LMDG)（CC BY 4.0）、[Evil-1](https://huggingface.co/tsubaki39/Evil-1)（CC BY-SA 4.0）、[Tatoeba](https://tatoeba.org)（CC BY 2.0）。完整的说明在 [tools/licenses/NOTICES.txt](tools/licenses/NOTICES.txt)。
