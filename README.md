# macime

Windows 上的输入法：补全英文单词，用拼音打中文，把中文译成英文发出去，也能说话出字。打字全在你自己的电脑上算。

An input method for Windows. It finishes English words as you type, writes Chinese from pinyin, sends it in English, and takes dictation. Typing is worked out on your own PC; nothing you type is sent anywhere. The settings window is in Chinese.

**[下载最新版 / Download](https://github.com/WENGENG-boop/macime/releases/latest)** · 64 位 Windows 10（1809 起）或 Windows 11

![官网首屏：打 jtwsqkdy，第一个候选是“今天晚上去看电影”](docs/hero.png)

| 按键 | 做什么 |
|---|---|
| <kbd>Shift</kbd> | 单按一下，切换中文和英文 |
| <kbd>空格</kbd>、<kbd>1</kbd>–<kbd>9</kbd> | 选第一个候选，或选第几个 |
| <kbd>Tab</kbd> | 打英文时补全整个单词；打完中文时译成英文并发送 |
| <kbd>Alt</kbd>+<kbd>`</kbd> | 按住说话出字，这个键可以换成别的 |

## 安装

1. 从 [Releases](https://github.com/WENGENG-boop/macime/releases/latest) 下载 `macime-setup-<版本>.exe`，约 433 MB。
2. 运行它。安装包还没有代码签名，Windows 可能提示“已保护你的电脑”：点“更多信息”，再点“仍要运行”。
3. 按 <kbd>Win</kbd>+<kbd>空格</kbd>，选“macime 拼音”。装完会打开一页引导，带你试打一分钟。

程序装在 `C:\Program Files\macime`，约 580 MB。你的用户词典、设置和密钥单独放在 `%APPDATA%\macime`，更新时不会动。卸载在 Windows 设置的“已安装的应用”里，卸载时会问要不要连这些一起删。

安装之前就开着的程序，要关掉重新打开才能用上。

## 怎么用

### 打中文

拼音可以打全，可以打一半，也可以只打首字母，不用先选模式。

| 按键 | 第一个候选 | |
|---|---|---|
| `xiawukaihui` | 下午开会 | 全拼 |
| `xiawkaih` | 下午开会 | 半全半缩 |
| `xwkh` | 下午开会 | 只打首字母 |
| `jtwsqkdy` | 今天晚上去看电影 | 整句首字母 |
| `zaigithubshang` | 在GitHub上 | 夹着英文 |

候选怎么排，要看你前面打了什么。同样是 `youyong`，在“夏天我们一起去”后面第一个是“游泳”，在“这个办法很”后面第一个是“有用”。选过的词会记在本机，下次靠前。

<kbd>-</kbd> <kbd>=</kbd> 翻页，<kbd>←</kbd> <kbd>→</kbd> 移动选择，<kbd>回车</kbd> 直接上屏字母，<kbd>Esc</kbd> 取消。

### 打英文

单按 <kbd>Shift</kbd> 切到英文。有把握猜到你要打的词时，光标下面会出现提示，按 <kbd>Tab</kbd> 补上；没有提示时，<kbd>Tab</kbd> 还是原来的作用。在终端里改用 <kbd>→</kbd>，把 <kbd>Tab</kbd> 留给命令行自己的补全。

### 翻译

打完一行中文按 <kbd>Tab</kbd>，这一行就换成英文，并替你按回车发送。终端里、或者消息有好几行时，不会自动按回车。

要先在设置的“翻译”里填一个你自己的接口：地址、密钥、模型。兼容 OpenAI 的都行。

### 语音

按住快捷键说话，松开就停；或者点一下一直说，再点一下结束。字直接出现在光标处，边说边改。说完按 <kbd>回车</kbd> 发送，按 <kbd>Tab</kbd> 译成英文，按 <kbd>Esc</kbd> 撤回。

要先在设置的“语音”里选一个识别服务：OpenRouter（有免费模型），或任何兼容 OpenAI 的接口。

### 设置

右键点任务栏上的“中”，或在开始菜单里打开“macime 设置”。可以调深浅色、候选框大小、每页候选个数、标点，也可以关掉任何一项功能。

## 更新

![设置里的“更新”页](docs/update.png)

在设置的“更新”页里能看到每个版本改了什么，点“下载并安装”就更新。

- 每天问一次 GitHub 有没有新版本，有就提醒一次，不会自己安装。可以在同一页关掉。
- 词库和模型没变时只下载约 5 MB，变了才下载整个安装包。
- 下载的文件要和 GitHub 上登记的 SHA-256 一致才会安装，断了或被改过都不会装。
- 更新时开着的程序不用关，它们重新打开后用上新版本。

## 准确率

整句第一个候选就对的比例。2026 年 12 月 29 日测，用的是刚装好、还没有学过任何习惯的状态。

| 怎么打（今天晚上） | 0.1.0 | 0.2.0 | 0.2.0 在前三个里 | 0.2.0 在第一页里 |
|---|---:|---:|---:|---:|
| 全拼 `jintianwanshang` | 72.0% | 76.9% | 86.2% | 87.6% |
| 每个词第一个字打全 `jintwans` | 51.3% | 64.7% | 78.0% | 80.8% |
| 一半的字只打首字母 `jintwshang` | 39.0% | 52.4% | 64.9% | 67.3% |
| 只打首字母 `jtws` | 12.9% | 27.1% | 36.2% | 38.4% |

还没发布的下一版认得“那”读 nei（人民日报和触宝两套的拼音都这样标），全拼从 76.9% 提到 78.1%，前三个里 87.8%，第一页里 89.3%。其中触宝从 60.6% 提到 64.5%，别的打法没变。

测试集是新做的 7000 个短句，来自五类文本：

- 2026 年 12 月 24 日以后新建的中文维基条目，Evil-1 训练时没见过
- 一份技术周刊
- 网上聊天（LCCC）
- 论文里常用的人民日报和触宝输入法两套，各 2000 句

后三种打法只测前三类，各 1000 句。参数在另一套同类句子上调，测试集只在定稿后跑一次；前面的字当作上文。脚本在 [tools/paper](tools/paper)。

同样 300 句，和谷歌输入法的在线接口比（全拼，谷歌那边没有上文）：

| | 维基 | 周刊 | 聊天 | 人民日报 | 触宝 |
|---|---:|---:|---:|---:|---:|
| 谷歌 | 53.3% | 85.3% | 70.3% | 77.0% | 51.0% |
| macime 0.2.0 | 75.0% | 91.7% | 78.3% | 80.3% | 57.0% |
| macime 下一版 | 75.0% | 91.7% | 78.3% | 80.7% | 61.0% |

以前这里的数字是用 [Tatoeba](https://tatoeba.org) 的短句测的，句子更短更常见，不能和上面直接比。

## 隐私

| 什么时候 | 发出去什么 | 发给谁 |
|---|---|---|
| 打字、选词、补全英文 | 什么都不发 | |
| 按 <kbd>Tab</kbd> 翻译 | 光标前的这一行，或刚说的话 | 你自己填的接口 |
| 语音 | 说话时的录音，macime 不存盘 | 你自己填的服务 |
| 检查更新 | 一次普通的网络请求，不带打字内容 | GitHub，可以关掉 |

- 选过的词和对应的字母记在本机的用户词典里。
- 光标前的上文只放在内存里，用来排序和猜英文单词，不写进文件。
- 接口密钥用 Windows 的 DPAPI 加密，只有你这个 Windows 账户能解开。
- 遇到密码框时不接管按键。

## 现在还不行的

- 32 位的老程序里不能用。
- 只有全拼和首字母，没有双拼。
- 安装包没有代码签名。
- 设置窗口只有中文。

## 它是怎么做的

```
 任何程序                    macime-server（后台，只有一个）
┌──────────────┐  命名管道  ┌───────────────────────────────────────┐
│ macime_tsf   │ ─ 按键 ──▶ │ librime + 雾凇词库    给出候选         │
│ 只转发按键    │ ◀─ 上屏 ── │ 句子解码 + Evil-1     按上文重新排序    │
└──────────────┘            │ n 元模型 + LSTM       猜英文单词       │
                            │ 候选条、提示、语音、翻译、检查更新       │
                            └───────────────────────────────────────┘
                              macime-settings   设置窗口、更新
```

Windows 会把输入法的 DLL 载入每一个程序，所以 DLL 里只放转发按键的代码，词库和模型都在单独的后台程序里。DLL 出问题时不接管按键，不会让你打不了字。

中文模型 [Evil-1](https://huggingface.co/tsubaki39/Evil-1) 有 7600 万参数，量化后 81 MB，在 CPU 上算，推理代码是自己写的（`crates/engine/src/llama.rs`、`simd.rs`）。整句的候选有三个来源：雾凇词库、按词拼句子的解码器（`decode.rs`），和 Evil-1 自己逐字母找出的句子（`beam.rs`，能打出词库里没有的人名、新词）；最后都由 Evil-1 按上文打分。在一台 Ryzen AI 7 H 350 笔记本上，打词时每按一键中位数 3 毫秒，打整句 15 到 30 毫秒，九成在 80 毫秒内；后台程序占内存约 240 MB。

## 开发

需要 Rust 和 Windows SDK。用 Rust 写成，界面直接画在 Direct2D 上。

| | |
|---|---|
| `crates/engine` | 拼音、排序、英文预测 |
| `crates/tsf` | Windows 载入每个程序的 DLL |
| `crates/ipc` | DLL 和后台程序之间的协议 |
| `crates/ui` | 后台程序、候选条、设置窗口、语音、翻译、更新 |
| `crates/cli` | 在终端里试打，和测准确率 |
| `tools` | 生成词库、训练模型、本机安装、打包发布 |
| `website` | 官网，`build.ps1` 把它合成一个文件 `macime.html` |

词库、模型和第三方文件太大，不在仓库里，要自己准备：

| 放在哪里 | 怎么来 |
|---|---|
| `third_party/librime` | [librime](https://github.com/rime/librime/releases) 的 Windows 64 位版 |
| `third_party/rime-ice` | [雾凇拼音](https://github.com/iDvel/rime-ice) |
| `data/shared` | `python tools/gen_data.py`，再运行 `cli deploy` 编译词库 |
| `data/lm/evil-1.q8_0.gguf` | [Evil-1](https://huggingface.co/tsubaki39/Evil-1) |
| `data/en/predict.bin` | `tools/train_en_lm.py`，再 `tools/export_en_bin.py` |
| `third_party/innosetup` | [Inno Setup 7](https://jrsoftware.org/isinfo.php)，打包才需要 |

```powershell
cargo build --release
cargo test --release                      # 单元测试
target\release\cli.exe try                # 在终端里试打
target\release\cli.exe keys jintian xwkh  # 看这些字母给出什么候选
tools\install.ps1                         # 装到本机，会弹一次管理员确认
```

项目文件夹里装的是开发版，用自己的 `data\user`，不会自动更新。

### 发布新版本

1. 改 `Cargo.toml` 里的版本号，提交并推送。
2. 运行：

   ```powershell
   tools\release.ps1 -Publish -Notes '第一条变化', '第二条变化'
   ```

它会编译、跑测试、用新用户的状态试打一次，做出两个安装包（完整的，和只有程序的），传到 GitHub，核对校验值，最后才公开。装好的 macime 一天之内就会看到。`-Notes` 就是用户在“更新”页里看到的，最多四行，写短一点。

不加 `-Publish` 只做安装包，不发布。

## 许可证

macime 自己的代码用 [MITNC-1.1](LICENSE)（MIT + No Capture）。可以免费使用、修改、分发和出售，商用也行，要保留版权声明和整份许可证。

它不授权给一类 AI 公司：用公开的内容训练通用模型，却限制公众拿它做正当研究、自己留着不受限的版本，或者只把最强的模型给挑选过的少数对象。具体条件和例外以 [LICENSE](LICENSE) 为准。NC 在这里不是“非商业”。

macime's own code is under [MITNC-1.1](LICENSE) (MIT + No Capture): free to use, change, share and sell, commercially too, except by the AI companies its Section 2 excludes. It is source-available, not OSI open source.

下面这些是别人的作品，各用各的许可证，不受 MITNC 的限制。

[librime](https://github.com/rime/librime)（BSD-3）、[雾凇拼音](https://github.com/iDvel/rime-ice)（GPL-3.0）、[万象语言模型](https://github.com/amzxyz/RIME-LMDG)（CC BY 4.0）、[Evil-1](https://huggingface.co/tsubaki39/Evil-1)（CC BY-SA 4.0）、[Tatoeba](https://tatoeba.org)（CC BY 2.0）。完整的说明在 [tools/licenses/NOTICES.txt](tools/licenses/NOTICES.txt)。
