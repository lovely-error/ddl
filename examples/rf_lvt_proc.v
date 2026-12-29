// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/rf_lvt_proc.ddl -o examples/rf_lvt_proc.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module rf_lvt_proc_core (
    input          clk,
    input          rst_n,
    input  [1:0]   cmd_wsalt,
    output [1:0]   cmd_rsalt,
    input  [191:0] cmd_data,
    output [1:0]   rd_wsalt,
    input  [1:0]   rd_rsalt,
    output [127:0] rd_data
);

  reg [1:0] v_state;
  reg [1:0] v_cmd_rsalt_q;
  reg [63:0] v_rd_e0;
  reg [63:0] v_rd_e1;
  reg [1:0] v_rd_wsalt_q;
  reg v_rd_valid_s1;
  reg v_rd_valid_s2;
  reg [95:0] v_q_r;
  reg [31:0] v_x_r;
  reg [31:0] v_y_r;

  reg [31:0] v_vals [0:255];
  reg [31:0] v_vals_q;

  wire v_cmd_empty = cmd_wsalt == v_cmd_rsalt_q;
  wire v_cmd_ridx = v_cmd_rsalt_q[0] ^ v_cmd_rsalt_q[1];
  wire [95:0] v_cmd_item = v_cmd_ridx ? cmd_data[191:96] : cmd_data[95:0];
  wire v_rd_full = v_rd_wsalt_q == (~rd_rsalt);
  wire v_rd_widx = v_rd_wsalt_q[0] ^ v_rd_wsalt_q[1];
  wire v_in_s0 = v_state == 2'd0;
  wire v_in_s1 = v_state == 2'd1;
  wire v_in_s2 = v_state == 2'd2;
  wire v_in_s3 = v_state == 2'd3;
  wire v_fire_s0 = v_in_s0 & (!v_cmd_empty);
  wire v_fire_s3 = v_in_s3 & (!v_rd_full);
  wire [31:0] w_47 = v_vals_q;
  wire [31:0] v_x_live = v_rd_valid_s1 ? w_47 : v_x_r;
  wire [31:0] w_54 = v_vals_q;
  wire [31:0] v_y_live = v_rd_valid_s2 ? w_54 : v_y_r;
  wire [63:0] w_60 = {v_x_live, v_y_live};
  wire w_104 = v_in_s1 | v_in_s2;
  wire [7:0] w_105 = v_in_s2 ? v_q_r[7:0] : v_q_r[15:8];

  assign cmd_rsalt = v_cmd_rsalt_q;
  assign rd_wsalt = v_rd_wsalt_q;
  assign rd_data = {v_rd_e1, v_rd_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_state <= 2'd0;
      v_cmd_rsalt_q <= 2'd0;
      v_rd_e0 <= 64'd0;
      v_rd_e1 <= 64'd0;
      v_rd_wsalt_q <= 2'd0;
      v_rd_valid_s1 <= 1'b0;
      v_rd_valid_s2 <= 1'b0;
      v_q_r <= 96'd0;
      v_x_r <= 32'd0;
      v_y_r <= 32'd0;
    end else begin
      v_state <= ((((v_fire_s0 | v_in_s1) | v_in_s2) | v_fire_s3) ? (v_fire_s0 ? 2'd1 : (v_in_s1 ? 2'd2 : (v_in_s2 ? 2'd3 : (v_fire_s3 ? 2'd0 : 2'd0)))) : v_state);
      v_cmd_rsalt_q <= (v_fire_s0 ? (v_cmd_rsalt_q ^ (v_cmd_ridx ? 2'd2 : 2'd1)) : v_cmd_rsalt_q);
      v_rd_e0 <= ((v_fire_s3 & (!v_rd_widx)) ? w_60 : v_rd_e0);
      v_rd_e1 <= ((v_fire_s3 & v_rd_widx) ? w_60 : v_rd_e1);
      v_rd_wsalt_q <= (v_fire_s3 ? (v_rd_wsalt_q ^ (v_rd_widx ? 2'd2 : 2'd1)) : v_rd_wsalt_q);
      v_rd_valid_s1 <= v_in_s1;
      v_rd_valid_s2 <= v_in_s2;
      v_q_r <= (v_fire_s0 ? v_cmd_item : v_q_r);
      v_x_r <= (v_rd_valid_s1 ? w_47 : v_x_r);
      v_y_r <= (v_rd_valid_s2 ? w_54 : v_y_r);
    end
  end

  // v_vals [0:255] -- block RAM: 2 sync write ports, sync reads
  always @(posedge clk) begin
    if (v_fire_s0) v_vals[v_cmd_item[95:88]] <= v_cmd_item[87:56];
    if (v_fire_s0) v_vals[v_cmd_item[55:48]] <= v_cmd_item[47:16];
    if (w_104) v_vals_q <= v_vals[w_105];
  end

endmodule

module ddl_wport_to_salt_96 (
    input          clk,
    input          rst_n,
    output [1:0]   o_wsalt,
    input  [1:0]   o_rsalt,
    output [191:0] o_data,
    output         can_receive,
    input          receive_en,
    input  [95:0]  data_write_in
);

  reg [95:0] v_o_e0;
  reg [95:0] v_o_e1;
  reg [1:0] v_o_wsalt_q;

  wire v_o_widx = v_o_wsalt_q[0] ^ v_o_wsalt_q[1];
  wire v_o_full = v_o_wsalt_q == (~o_rsalt);
  wire v_room = !v_o_full;
  wire v_push = receive_en & v_room;

  assign can_receive = v_room;
  assign o_data = {v_o_e1, v_o_e0};
  assign o_wsalt = v_o_wsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_o_e0 <= 96'd0;
      v_o_e1 <= 96'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module ddl_salt_to_rport_64 (
    input          clk,
    input          rst_n,
    input  [1:0]   i_wsalt,
    output [1:0]   i_rsalt,
    input  [127:0] i_data,
    output         has_data,
    input          drop_item,
    output [63:0]  data_read_out
);

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [63:0] v_i_item = v_i_ridx ? i_data[127:64] : i_data[63:0];
  wire v_take = v_has_item & drop_item;

  assign data_read_out = v_i_item;
  assign has_data = v_has_item;
  assign i_rsalt = v_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_rsalt_q <= 2'd0;
    end else begin
      v_rsalt_q <= (v_take ? (v_rsalt_q ^ (v_i_ridx ? 2'd2 : 2'd1)) : v_rsalt_q);
    end
  end

endmodule

module rf_lvt_proc (
    input         clk,
    input         rst_n,
    output        cmd_can_receive,
    input         cmd_receive_en,
    input  [95:0] cmd_data_write_in,
    output        rd_has_data,
    input         rd_drop_item,
    output [63:0] rd_data_read_out
);

  wire [1:0] cmd_wsalt;
  wire [1:0] cmd_rsalt;
  wire [191:0] cmd_data;
  wire [1:0] rd_wsalt;
  wire [1:0] rd_rsalt;
  wire [127:0] rd_data;

  ddl_wport_to_salt_96 u_cmd_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (cmd_wsalt),
    .o_rsalt       (cmd_rsalt),
    .o_data        (cmd_data),
    .can_receive   (cmd_can_receive),
    .receive_en    (cmd_receive_en),
    .data_write_in (cmd_data_write_in)
  );

  ddl_salt_to_rport_64 u_rd_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (rd_wsalt),
    .i_rsalt       (rd_rsalt),
    .i_data        (rd_data),
    .has_data      (rd_has_data),
    .drop_item     (rd_drop_item),
    .data_read_out (rd_data_read_out)
  );

  rf_lvt_proc_core u_rf_lvt_proc_core (
    .clk       (clk),
    .rst_n     (rst_n),
    .cmd_wsalt (cmd_wsalt),
    .cmd_rsalt (cmd_rsalt),
    .cmd_data  (cmd_data),
    .rd_wsalt  (rd_wsalt),
    .rd_rsalt  (rd_rsalt),
    .rd_data   (rd_data)
  );

endmodule
