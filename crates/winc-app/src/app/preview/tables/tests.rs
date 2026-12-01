//! `tables` 的测试辅助：等待当前标签的表格读取完成，按正常路径收下结果。

use super::*;

impl App {
    /// 等当前标签的表格读好，按正常路径收下。
    pub(crate) fn wait_for_tables(&mut self) {
        let wait = std::time::Duration::from_secs(10);
        loop {
            self.advance_tables();
            if self.preview.tables.pending.is_empty() {
                break;
            }
            let done = self
                .preview
                .tables
                .receiver
                .recv_timeout(wait)
                .expect("表格一直没读好");
            // 放回通道，按正常路径收下。
            let _ = self.preview.tables.sender.send(done);
            self.poll_tables();
        }
        crate::app::snapshot::paint(self);
    }

    /// 等当前标签的过滤算好（显示的行和打开的下拉的值列表），按正常路径收下。
    pub(crate) fn wait_for_filters(&mut self) {
        let wait = std::time::Duration::from_secs(10);
        loop {
            self.advance_filters();
            self.advance_filter_values();
            if self.preview.filters.rows_pending.is_empty()
                && self.preview.filters.values_pending.is_empty()
            {
                break;
            }
            if !self.preview.filters.rows_pending.is_empty() {
                let done = self
                    .preview
                    .filters
                    .rows_receiver
                    .recv_timeout(wait)
                    .expect("过滤一直没算好");
                // 放回通道，按正常路径收下。
                let _ = self.preview.filters.rows_sender.send(done);
                self.poll_filters();
            }
            if !self.preview.filters.values_pending.is_empty() {
                let done = self
                    .preview
                    .filters
                    .values_receiver
                    .recv_timeout(wait)
                    .expect("值列表一直没算好");
                let _ = self.preview.filters.values_sender.send(done);
                self.poll_filter_values();
            }
        }
        crate::app::snapshot::paint(self);
    }
}
