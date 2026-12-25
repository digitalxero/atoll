// Run using tests/e2e.py --jdbc. All secrets come from a disposable peer.
import java.math.BigDecimal;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.sql.*;
import java.util.*;
import org.postgresql.PGConnection;
import org.postgresql.fastpath.FastpathArg;

public final class PostgresDriver {
    private static void check(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }

    private static Connection connect(String mode) throws SQLException {
        var settings = new Properties();
        settings.setProperty("user", System.getenv("PGUSER"));
        settings.setProperty("password", System.getenv("PGPASSWORD"));
        settings.setProperty("sslmode", "verify-full");
        settings.setProperty("sslrootcert", System.getenv("PGSSLROOTCERT"));
        settings.setProperty("channelBinding", "require");
        settings.setProperty("preferQueryMode", mode);
        settings.setProperty("prepareThreshold", "1");
        settings.setProperty("ApplicationName", "Atoll JDBC qualification");
        settings.setProperty("socketTimeout", "12");
        String url = "jdbc:postgresql://" + System.getenv("PGHOST") + ":" +
            System.getenv("PGPORT") + "/" + System.getenv("PGDATABASE");
        return DriverManager.getConnection(url, settings);
    }

    public static void main(String[] args) throws Exception {
        try (Connection db = connect("extended"); Statement s = db.createStatement()) {
            check(db.isValid(2), "JDBC liveness");
            var fast = db.unwrap(PGConnection.class).getFastpathAPI();
            var argsInt = new FastpathArg[]{new FastpathArg(17), new FastpathArg(25)};
            check(ByteBuffer.wrap(fast.fastpath(177, argsInt)).getInt() == 42, "int4pl FunctionCall");
            var argsText = new FastpathArg[]{new FastpathArg("coral")};
            check(new String(fast.fastpath(871, argsText), StandardCharsets.UTF_8).equals("CORAL"), "upper FunctionCall");
            try {
                fast.fastpath(0, new FastpathArg[0]);
                throw new AssertionError("unknown FunctionCall was accepted");
            } catch (SQLException e) {
                check("42883".equals(e.getSQLState()), "FunctionCall error");
            }
            try (var current = s.executeQuery("SELECT pg_backend_pid()")) {
                check(current.next() && current.getInt(1) == ByteBuffer.wrap(
                        fast.fastpath(2026, new FastpathArg[0])).getInt(), "ReadyForQuery after FunctionCall");
            }
            s.execute("CREATE TABLE jdbc_test (id bigint PRIMARY KEY, label text, total numeric, data bytea)");
            var metadataApi = db.getMetaData();
            try (var names = metadataApi.getTables(null, "public", "jdbc_test", new String[]{"TABLE"})) {
                check(names.next() && "jdbc_test".equals(names.getString("TABLE_NAME")), "discover the user table");
            }
            try (var columns = metadataApi.getColumns(null, "public", "jdbc_test", "%")) {
                int count = 0;
                while (columns.next()) count++;
                check(count == 4, "discover four columns");
            }
            try (var keys = metadataApi.getPrimaryKeys(null, "public", "jdbc_test")) {
                check(keys.next() && "id".equals(keys.getString("COLUMN_NAME")), "discover the primary key");
            }
            try (var keys = metadataApi.getPrimaryKeys(null, "public", "orders")) {
                check(keys.next() && keys.getInt("KEY_SEQ") == 1 && "customer_id".equals(keys.getString("COLUMN_NAME")), "first key");
                check(keys.next() && keys.getInt("KEY_SEQ") == 2 && "id".equals(keys.getString("COLUMN_NAME")), "second key");
                check(!keys.next(), "composite key arity");
            }
            db.setAutoCommit(false);
            try (var put = db.prepareStatement("INSERT INTO jdbc_test VALUES (?, ?, ?, ?)")) {
                for (int i = 1; i <= 7; i++) {
                    put.setLong(1, i);
                    put.setString(2, "東京 " + i);
                    put.setBigDecimal(3, new BigDecimal("9007199254740993.25"));
                    put.setBytes(4, new byte[] {0, (byte) i, (byte) 255});
                    put.addBatch();
                }
                check(Arrays.equals(put.executeBatch(), new int[]{1,1,1,1,1,1,1}), "batch counts");
            }
            Savepoint marker = db.setSavepoint("stable");
            try {
                s.execute("INSERT INTO jdbc_test (id) VALUES (1)");
                throw new AssertionError("duplicate accepted");
            } catch (SQLException expected) {
                check("23505".equals(expected.getSQLState()), "duplicate SQLSTATE " + expected.getSQLState());
            }
            db.rollback(marker);
            db.releaseSavepoint(marker);
            db.commit();
            try (var select = db.prepareStatement("SELECT id, label, total, data FROM jdbc_test WHERE id > ? ORDER BY id")) {
                select.setFetchSize(2);
                for (long minimum : new long[]{0,1,5}) {
                    select.setLong(1, minimum);
                    try (var rows = select.executeQuery()) {
                        var metadata = rows.getMetaData();
                        check(metadata.getColumnType(1) == Types.BIGINT && metadata.getColumnType(3) == Types.NUMERIC, "result types");
                        long index = minimum;
                        while (rows.next()) {
                            index++;
                            check(rows.getLong(1) == index, "bigint value");
                            check(rows.getString(2).equals("東京 " + index), "UTF-8");
                            check(rows.getBigDecimal(3).compareTo(new BigDecimal("9007199254740993.25")) == 0, "numeric precision");
                            check(Arrays.equals(rows.getBytes(4), new byte[] {0, (byte) index, (byte) 255}), "binary bytes");
                        }
                        check(index == 7, "suspended portal");
                    }
                }
            }
            db.commit();
            db.setAutoCommit(true);
            var copy = db.unwrap(PGConnection.class).getCopyAPI();
            long inserted = copy.copyIn("COPY jdbc_test (id,label) FROM STDIN", new java.io.StringReader("8\tcopy\n"));
            check(inserted == 1, "copy count");
            var buffer = new java.io.StringWriter();
            copy.copyOut("COPY (SELECT id,label FROM jdbc_test WHERE id=8) TO STDOUT", buffer);
            check(buffer.toString().equals("8\tcopy\n"), "copy data");
        }
        try (Connection db = connect("simple"); Statement s = db.createStatement();
             ResultSet rs = s.executeQuery("SELECT COUNT(*) FROM jdbc_test")) {
            check(rs.next() && rs.getLong(1) == 8, "simple protocol visibility");
        }
        System.out.println("pgJDBC verified TLS, channel binding, FunctionCall, error recovery, metadata, batches, savepoint, numeric, bytea, prepared fetch and COPY");
    }
}
