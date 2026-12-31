<!-- 中文或 English 均可。目标分支：main。删掉不适用的项，未测试请写明。 -->
<!-- Target main. Remove inapplicable items and mark anything you could not verify. -->

## 改动 / Change

<!-- 关联议题；用一句话说明 VJ 之前遇到了什么，现在会怎样。 -->
<!-- Link the issue and describe the old and new behavior. -->

## 验证 / Verification

<!-- 给出可复现步骤、平台、实际运行的命令与结果。界面改动可附脱敏截图。 -->
<!-- Include steps, platform, commands and results. Redact any screenshots. -->

- 已验证 / Tested:
- 未验证 / Not tested:

## 演出与兼容性 / Live impact and compatibility

<!-- 如涉及输出，分别描述预监、观众屏、取消和恢复。性能对比请注明分辨率、帧率和设备。 -->
<!-- For live changes, describe preview, program output, cancellation and recovery. Include setup for benchmarks. -->
<!-- 工程、插件、协议或默认值有变时，说明旧版兼容性及回退方式。 -->
<!-- Describe compatibility and rollback for project, plugin, protocol or default changes. -->

## 提交前 / Before review

- [ ] 改动在独立社区版中可用，不依赖 Pro 或私有环境。 / Works in Community without Pro or private dependencies.
- [ ] 已检查暂存差异，不含密钥、私有脚本、闭源二进制、客户工程或未授权素材。 / Checked the diff for secrets, private scripts, proprietary binaries, client shows and restricted assets.
- [ ] 已按改动范围更新测试、文档及必要的许可说明。 / Updated relevant tests, docs and notices.
