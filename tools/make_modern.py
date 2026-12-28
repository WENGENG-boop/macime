"""Build data/bench/modern.tsv: everyday words of today's chats and apps, which the corpora the
character model was trained on (film subtitles, Tatoeba) hardly know. Same columns as word.tsv
(context, target, quanpin, flypy, abbreviated), no context; abbreviated is the first syllable
spelled and the rest as initials (weix).

The list was written down before anything was tuned on it. Tune on the even rows, report the odd.
"""
import pathlib

from pypinyin import Style, lazy_pinyin

ROOT = pathlib.Path(__file__).parent.parent
WORDS = """
微信 朋友圈 抖音 淘宝 支付宝 外卖 快递 高铁 美团 小红书 公众号 小程序 二维码 直播 视频 网红 点赞 评论 转发 私信
群聊 红包 转账 付款 扫码 打卡 加班 请假 开会 会议 链接 文件 截图 截屏 下载 上传 更新 软件 手机 电脑
充电 耳机 蓝牙 密码 账号 登录 注册 客服 退款 退货 下单 订单 优惠 会员 充值 流量 网速 信号 定位 导航
地铁 打车 滴滴 单车 疫情 口罩 疫苗 健身 减肥 奶茶 咖啡 火锅 烧烤 追剧 综艺 动漫 游戏 王者 段子 表情包
同事 老板 领导 客户 项目 方案 需求 产品 运营 设计 代码 程序员 测试 上线 服务器 数据 算法 模型 人工智能 机器人
芯片 新能源 电动车 特斯拉 比亚迪 华为 小米 苹果 腾讯 阿里 百度 京东 拼多多 知乎 微博 豆包 充电宝 驾照 房租 工资
""".split()

rows = []
for w in dict.fromkeys(WORDS):
    syl = lazy_pinyin(w, style=Style.NORMAL, v_to_u=False)
    rows.append(("", w, "".join(syl), "", syl[0] + "".join(s[0] for s in syl[1:])))
(ROOT / "data/bench/modern.tsv").write_text("".join("\t".join(r) + "\n" for r in rows), "utf-8", newline="\n")
print(len(rows), "words", rows[:3])
