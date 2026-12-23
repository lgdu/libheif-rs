# 静态 HDR 元数据对照

在 Linux 上从仓库根目录运行。需要 Rust 工具链、Python 3、支持 C++17 的编译器及 [libheif 参考构建](../../libheif/build.sh)。默认使用 `target/libheif-bench/install` 下的 libheif 1.23.7。可用 `--prefix` 指向另一份同版本安装目录。

```bash
python3 benchmarks/heic-iso/metadata/check.py
python3 benchmarks/heic-iso/metadata/check.py --photos /path/to/photos/*.heic
```

- 对照 `heif_mastering_display_colour_volume_decode` 的 65,536 个向量覆盖全部 16 位坐标及亮度边界。按原始字节比较 8 个单精度坐标和 2 个双精度亮度值。
- 六个合成容器覆盖属性缺失、仅 `clli`、仅 `mdcv`、两者共存、全零与全一位模式。用原版主图句柄的两对 `has` 和 `get` 接口核对 Rust `ImageIndex::hdr_metadata` 的存在标志及原始字段。合成容器使用占位图像数据，全程无需解码像素。
- 可选实拍输入沿用主图检查。只读取直接关联到主图的属性，另外关联在 `tmap` 上的元数据需以该项 ID 单独查询。测试不会改写或上传输入文件，结果按顺序编号。两端任一解析失败或输出不一致均返回非零状态。

本工具只对照读取与数值换算。性能、HDR 画面合成及显示色彩管理见[上级目录](../README.md)。
